import {
  Contract,
  SorobanRpc,
  TransactionBuilder,
  BASE_FEE,
  Keypair,
  nativeToScVal,
  scValToNative,
  xdr,
} from "@stellar/stellar-sdk";
import { ClaimableReward, GovernorConfig, VotingRewardsEpoch } from "./types";
import {
  VotingRewardsError,
  VotingRewardsErrorCode,
  parseVotingRewardsError,
} from "./errors";
import { createRetry, isNetworkError, hexToBytes32, type RetryFunction } from "./utils";
import { getNetworkPassphrase, getRpcUrl } from "./network";

export type VotingRewardsConfig = GovernorConfig;

interface SubmitResult {
  hash: string;
  confirmed: SorobanRpc.Api.GetSuccessfulTransactionResponse;
}

/**
 * VotingRewardsClient — interact with a deployed NebGov voting-rewards
 * contract (Issue #1011).
 *
 * The program pays voters for participating: a funded token pool is split
 * per epoch across everyone who cast a vote during it, proportional to the
 * voting power they cast. Eligibility is computed off-chain from the
 * indexer's vote history; only a Merkle root of each epoch's
 * `(address, amount)` set is published on-chain, and each voter claims their
 * own reward against it with a proof.
 *
 * Proofs are *not* recomputed client-side: {@link getClaimableRewards} reads
 * them from the backend, which built them from the same tree whose root was
 * published, so a claim can never be assembled against a different tree than
 * the one the contract will verify against.
 *
 * @example
 * const client = new VotingRewardsClient({
 *   governorAddress: "CABC...",
 *   timelockAddress: "CDEF...",
 *   votesAddress: "CGHI...",
 *   votingRewardsAddress: "CJKL...",
 *   backendUrl: "https://api.example.com",
 *   network: "testnet",
 * });
 *
 * const rewards = await client.getClaimableRewards(address);
 * for (const reward of rewards.filter((r) => !r.claimed)) {
 *   await client.claim(signer, reward.epochId, reward.amount, reward.merkleProof);
 * }
 */
export class VotingRewardsClient {
  private readonly config: VotingRewardsConfig;
  private readonly server: SorobanRpc.Server;
  private readonly contract: Contract;
  private readonly networkPassphrase: string;
  private readonly retry: RetryFunction;

  constructor(config: VotingRewardsConfig) {
    if (!config.votingRewardsAddress) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.TransactionFailed,
        "VotingRewardsClient requires config.votingRewardsAddress",
      );
    }
    this.config = config;
    const rpcUrl = getRpcUrl(config.network, config.rpcUrl);
    this.server = new SorobanRpc.Server(rpcUrl, { allowHttp: false });
    this.contract = new Contract(config.votingRewardsAddress);
    this.networkPassphrase = getNetworkPassphrase(config.network);
    this.retry = createRetry(config, { retryOn: isNetworkError });
  }

  private readAccount(): string {
    return this.config.simulationAccount ?? this.config.votingRewardsAddress!;
  }

  private proofToScVal(proof: string[]): xdr.ScVal {
    return xdr.ScVal.scvVec(
      proof.map((node) => nativeToScVal(hexToBytes32(node), { type: "bytes" })),
    );
  }

  private async simulate(fnName: string, ...args: xdr.ScVal[]): Promise<xdr.ScVal | undefined> {
    return this.retry(async () => {
      const result = await this.server.simulateTransaction(
        new TransactionBuilder(await this.server.getAccount(this.readAccount()), {
          fee: BASE_FEE,
          networkPassphrase: this.networkPassphrase,
        })
          .addOperation(this.contract.call(fnName, ...args))
          .setTimeout(30)
          .build(),
      );

      if (SorobanRpc.Api.isSimulationError(result)) {
        throw parseVotingRewardsError({ status: "ERROR", error: result.error });
      }

      return (result as SorobanRpc.Api.SimulateTransactionSuccessResponse).result?.retval;
    });
  }

  private async submit(
    signer: Keypair,
    fnName: string,
    ...args: xdr.ScVal[]
  ): Promise<SubmitResult> {
    return this.retry(async () => {
      const account = await this.server.getAccount(signer.publicKey());
      const tx = new TransactionBuilder(account, {
        fee: BASE_FEE,
        networkPassphrase: this.networkPassphrase,
      })
        .addOperation(this.contract.call(fnName, ...args))
        .setTimeout(30)
        .build();

      const prepared = await this.server.prepareTransaction(tx);
      prepared.sign(signer);

      const result = await this.server.sendTransaction(prepared);
      if (result.status === "ERROR") {
        throw parseVotingRewardsError(result);
      }
      const confirmed = await this.pollForConfirmation(result.hash);
      return { hash: result.hash, confirmed };
    });
  }

  /**
   * Same as {@link submit}, but for wallet-extension signing flows: takes
   * the signer's public key plus a callback that signs an unsigned XDR
   * envelope instead of a raw {@link Keypair}.
   */
  private async submitWithSign(
    signerPublicKey: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
    fnName: string,
    ...args: xdr.ScVal[]
  ): Promise<SubmitResult> {
    return this.retry(async () => {
      const account = await this.server.getAccount(signerPublicKey);
      const tx = new TransactionBuilder(account, {
        fee: BASE_FEE,
        networkPassphrase: this.networkPassphrase,
      })
        .addOperation(this.contract.call(fnName, ...args))
        .setTimeout(30)
        .build();

      const prepared = await this.server.prepareTransaction(tx);
      const signedXdr = await signUnsignedXdr(prepared.toXDR());
      const signed = TransactionBuilder.fromXDR(signedXdr, this.networkPassphrase);

      const result = await this.server.sendTransaction(signed);
      if (result.status === "ERROR") {
        throw parseVotingRewardsError(result);
      }
      const confirmed = await this.pollForConfirmation(result.hash);
      return { hash: result.hash, confirmed };
    });
  }

  private parseEpoch(native: Record<string, unknown>): VotingRewardsEpoch {
    const rawRoot = native.merkle_root;
    let merkleRoot: string | null = null;
    if (rawRoot !== null && rawRoot !== undefined) {
      merkleRoot =
        typeof rawRoot === "string" ? rawRoot : Buffer.from(rawRoot as Uint8Array).toString("hex");
    }

    return {
      id: BigInt(native.id as bigint | number | string),
      startLedger: Number(native.start_ledger),
      endLedger: Number(native.end_ledger),
      merkleRoot,
      totalRewardAmount: BigInt(native.total_reward_amount as bigint | number | string),
      claimedAmount: BigInt(native.claimed_amount as bigint | number | string),
      finalized: Boolean(native.finalized),
    };
  }

  /** Read one epoch's on-chain record, or `null` when it does not exist. */
  async getEpoch(epochId: bigint | number): Promise<VotingRewardsEpoch | null> {
    const raw = await this.simulate(
      "get_epoch",
      nativeToScVal(BigInt(epochId), { type: "u64" }),
    );
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_epoch",
      );
    }
    const native = scValToNative(raw) as Record<string, unknown> | null | undefined;
    return native == null ? null : this.parseEpoch(native);
  }

  /** Claim dispute window length in ledgers. */
  async getClaimDelay(): Promise<number> {
    const raw = await this.simulate("get_claim_delay");
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_claim_delay",
      );
    }
    return Number(scValToNative(raw));
  }

  /** Ledger when epoch root was published, or null. */
  async getEpochPublishedLedger(epochId: bigint | number): Promise<number | null> {
    const raw = await this.simulate(
      "get_epoch_published_ledger",
      nativeToScVal(BigInt(epochId), { type: "u64" }),
    );
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_epoch_published_ledger",
      );
    }
    const native = scValToNative(raw) as number | null | undefined;
    return native == null ? null : Number(native);
  }

  /** The epoch currently accepting votes. */
  async getCurrentEpochId(): Promise<bigint> {
    const raw = await this.simulate("get_current_epoch_id");
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_current_epoch_id",
      );
    }
    return BigInt(scValToNative(raw) as bigint | number | string);
  }

  /**
   * Reward tokens held by the contract that aren't already committed to a
   * published epoch — the ceiling the next epoch can be published for.
   */
  async getAvailablePool(): Promise<bigint> {
    const raw = await this.simulate("get_available_pool");
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_available_pool",
      );
    }
    return BigInt(scValToNative(raw) as bigint | number | string);
  }

  /**
   * The address allowed to publish epoch roots. In the intended deployment
   * this is the governor contract itself, so publishing is a
   * governance-executed action rather than a trusted operator key.
   */
  async getAdmin(): Promise<string> {
    const raw = await this.simulate("get_admin");
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_admin",
      );
    }
    return String(scValToNative(raw));
  }

  /** The proposed next admin, or `null` when no transfer is in progress. */
  async getPendingAdmin(): Promise<string | null> {
    const raw = await this.simulate("get_pending_admin");
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from get_pending_admin",
      );
    }
    const pendingAdmin = scValToNative(raw);
    return pendingAdmin == null ? null : String(pendingAdmin);
  }

  /** Propose a new admin; the current admin remains active until acceptance. */
  async proposeAdmin(admin: Keypair, newAdmin: string): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "propose_admin",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(newAdmin, { type: "address" }),
    );
    return hash;
  }

  /** Wallet-signing variant of {@link proposeAdmin}. */
  async proposeAdminWithSign(
    adminPublicKey: string,
    newAdmin: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    const { hash } = await this.submitWithSign(
      adminPublicKey,
      signUnsignedXdr,
      "propose_admin",
      nativeToScVal(adminPublicKey, { type: "address" }),
      nativeToScVal(newAdmin, { type: "address" }),
    );
    return hash;
  }

  /** Accept the pending admin transfer using the proposed admin's signature. */
  async acceptAdmin(newAdmin: Keypair): Promise<string> {
    const { hash } = await this.submit(
      newAdmin,
      "accept_admin",
      nativeToScVal(newAdmin.publicKey(), { type: "address" }),
    );
    return hash;
  }

  /** Wallet-signing variant of {@link acceptAdmin}. */
  async acceptAdminWithSign(
    newAdminPublicKey: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    const { hash } = await this.submitWithSign(
      newAdminPublicKey,
      signUnsignedXdr,
      "accept_admin",
      nativeToScVal(newAdminPublicKey, { type: "address" }),
    );
    return hash;
  }

  /** Sweep unclaimed rewards from a finalized epoch back into the pool. Admin-only. */
  async sweepEpoch(admin: Keypair, epochId: bigint | number): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "sweep_epoch",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
    );
    return hash;
  }

  /** Update the epoch duration used for future epochs. Admin-only. */
  async updateEpochDuration(admin: Keypair, newDurationLedgers: number): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "update_epoch_duration",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(newDurationLedgers, { type: "u32" }),
    );
    return hash;
  }

  /** Set claim dispute window in ledgers. Admin-only. */
  async setClaimDelay(admin: Keypair, delayLedgers: number): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "set_claim_delay",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(delayLedgers, { type: "u32" }),
    );
    return hash;
  }

  /** Revoke a published root during the dispute window. Admin-only. */
  async revokeEpochRoot(admin: Keypair, epochId: bigint | number): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "revoke_epoch_root",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
    );
    return hash;
  }

  /** Whether `address` has already claimed its reward for `epochId`. */
  async hasClaimed(epochId: bigint | number, address: string): Promise<boolean> {
    const raw = await this.simulate(
      "has_claimed",
      nativeToScVal(BigInt(epochId), { type: "u64" }),
      nativeToScVal(address, { type: "address" }),
    );
    if (!raw) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.MissingReturnValue,
        "No return value from has_claimed",
      );
    }
    return Boolean(scValToNative(raw));
  }

  /** Submit an on-chain claim for one epoch. Returns the tx hash. */
  async claim(
    claimant: Keypair,
    epochId: bigint | number,
    amount: bigint,
    proof: string[],
  ): Promise<string> {
    const { hash } = await this.submit(
      claimant,
      "claim",
      nativeToScVal(claimant.publicKey(), { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
      nativeToScVal(amount, { type: "i128" }),
      this.proofToScVal(proof),
    );
    return hash;
  }

  /** Wallet-signing variant of {@link claim} */
  async claimWithSign(
    claimantPublicKey: string,
    epochId: bigint | number,
    amount: bigint,
    proof: string[],
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    const { hash } = await this.submitWithSign(
      claimantPublicKey,
      signUnsignedXdr,
      "claim",
      nativeToScVal(claimantPublicKey, { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
      nativeToScVal(amount, { type: "i128" }),
      this.proofToScVal(proof),
    );
    return hash;
  }

  /** Submit one transaction that claims multiple epoch rewards. */
  async claimMany(
    claimant: Keypair,
    claims: Array<{ epochId: bigint | number; amount: bigint; proof: string[] }>,
  ): Promise<string> {
    const { hash } = await this.submit(
      claimant,
      "claim_many",
      nativeToScVal(claimant.publicKey(), { type: "address" }),
      this.claimsToScVal(claims),
    );
    return hash;
  }

  /** Wallet-signing variant of {@link claimMany}. */
  async claimManyWithSign(
    claimantPublicKey: string,
    claims: Array<{ epochId: bigint | number; amount: bigint; proof: string[] }>,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    const { hash } = await this.submitWithSign(
      claimantPublicKey,
      signUnsignedXdr,
      "claim_many",
      nativeToScVal(claimantPublicKey, { type: "address" }),
      this.claimsToScVal(claims),
    );
    return hash;
  }

  private claimsToScVal(
    claims: Array<{ epochId: bigint | number; amount: bigint; proof: string[] }>,
  ): xdr.ScVal {
    return xdr.ScVal.scvVec(
      claims.map((c) =>
        xdr.ScVal.scvMap([
          new xdr.ScMapEntry({
            key: xdr.ScVal.scvSymbol("amount"),
            val: nativeToScVal(c.amount, { type: "i128" }),
          }),
          new xdr.ScMapEntry({
            key: xdr.ScVal.scvSymbol("epoch_id"),
            val: nativeToScVal(BigInt(c.epochId), { type: "u64" }),
          }),
          new xdr.ScMapEntry({
            key: xdr.ScVal.scvSymbol("proof"),
            val: this.proofToScVal(c.proof),
          }),
        ]),
      ),
    );
  }

  /** Transfer `amount` of the reward token into the pool. Returns the tx hash. */
  async fundPool(funder: Keypair, amount: bigint): Promise<string> {
    const { hash } = await this.submit(
      funder,
      "fund_pool",
      nativeToScVal(funder.publicKey(), { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    );
    return hash;
  }

  /** Wallet-signing variant of {@link fundPool} */
  async fundPoolWithSign(
    funderPublicKey: string,
    amount: bigint,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    const { hash } = await this.submitWithSign(
      funderPublicKey,
      signUnsignedXdr,
      "fund_pool",
      nativeToScVal(funderPublicKey, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    );
    return hash;
  }

  /** Withdraw unallocated pool funds. Admin-only. */
  async withdrawUnallocated(
    admin: Keypair,
    to: string,
    amount: bigint,
  ): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "withdraw_unallocated",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(to, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    );
    return hash;
  }

  /** Encode calldata for a governance-executed `withdraw_unallocated` call. */
  encodeWithdrawUnallocatedCalldata(
    adminAddress: string,
    to: string,
    amount: bigint,
  ): { target: string; fnName: string; calldata: Buffer } {
    const args = xdr.ScVal.scvVec([
      nativeToScVal(adminAddress, { type: "address" }),
      nativeToScVal(to, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    ]);
    return {
      target: this.config.votingRewardsAddress!,
      fnName: "withdraw_unallocated",
      calldata: Buffer.from(args.toXDR()),
    };
  }

  /** Roll the program into its next epoch. Permissionless once the current epoch has ended. */
  async startNextEpoch(caller: Keypair): Promise<string> {
    const { hash } = await this.submit(caller, "start_next_epoch");
    return hash;
  }

  /**
   * Publish an epoch's Merkle root directly, as the contract's admin.
   *
   * Only usable when the admin is a plain keypair. When the admin is the
   * governor contract — the intended deployment, so publishing is itself a
   * governance-executed action — use {@link encodePublishEpochRootCalldata}
   * to package the same call as proposal calldata instead.
   */
  async publishEpochRoot(
    admin: Keypair,
    epochId: bigint | number,
    merkleRoot: string,
    totalRewardAmount: bigint,
  ): Promise<string> {
    const { hash } = await this.submit(
      admin,
      "publish_epoch_root",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
      nativeToScVal(hexToBytes32(merkleRoot), { type: "bytes" }),
      nativeToScVal(totalRewardAmount, { type: "i128" }),
    );
    return hash;
  }

  /**
   * Encode calldata for a `publish_epoch_root` action targeting this
   * contract, for use as one of a governance proposal's
   * `targets`/`fnNames`/`calldatas`.
   *
   * Built with explicit per-arg type hints rather than the generic
   * `encodeCalldata()` helper, for the same reason
   * `ProposalBondsClient.encodeSlashCalldata` is: that helper would infer
   * `ScVal.scvString` for a plain address string, and the contract's
   * `Address` parameter would trap on execution.
   */
  encodePublishEpochRootCalldata(
    adminAddress: string,
    epochId: bigint | number,
    merkleRoot: string,
    totalRewardAmount: bigint,
  ): { target: string; fnName: string; calldata: Buffer } {
    const args = xdr.ScVal.scvVec([
      nativeToScVal(adminAddress, { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
      nativeToScVal(hexToBytes32(merkleRoot), { type: "bytes" }),
      nativeToScVal(totalRewardAmount, { type: "i128" }),
    ]);
    return {
      target: this.config.votingRewardsAddress!,
      fnName: "publish_epoch_root",
      calldata: Buffer.from(args.toXDR()),
    };
  }

  /** Encode calldata for a governance-executed `sweep_epoch` call. */
  encodeSweepEpochCalldata(
    adminAddress: string,
    epochId: bigint | number,
  ): { target: string; fnName: string; calldata: Buffer } {
    const args = xdr.ScVal.scvVec([
      nativeToScVal(adminAddress, { type: "address" }),
      nativeToScVal(BigInt(epochId), { type: "u64" }),
    ]);
    return {
      target: this.config.votingRewardsAddress!,
      fnName: "sweep_epoch",
      calldata: Buffer.from(args.toXDR()),
    };
  }

  /** Encode calldata for a governance-executed `update_epoch_duration` call. */
  encodeUpdateEpochDurationCalldata(
    adminAddress: string,
    newDurationLedgers: number,
  ): { target: string; fnName: string; calldata: Buffer } {
    const args = xdr.ScVal.scvVec([
      nativeToScVal(adminAddress, { type: "address" }),
      nativeToScVal(newDurationLedgers, { type: "u32" }),
    ]);
    return {
      target: this.config.votingRewardsAddress!,
      fnName: "update_epoch_duration",
      calldata: Buffer.from(args.toXDR()),
    };
  }

  private async pollForConfirmation(
    hash: string,
    retries = 10,
    delayMs = 2000,
  ): Promise<SorobanRpc.Api.GetSuccessfulTransactionResponse> {
    for (let i = 0; i < retries; i++) {
      await new Promise((r) => setTimeout(r, delayMs));
      const status = await this.retry(() => this.server.getTransaction(hash));
      if (status.status === SorobanRpc.Api.GetTransactionStatus.SUCCESS) {
        return status as SorobanRpc.Api.GetSuccessfulTransactionResponse;
      }
      if (status.status === SorobanRpc.Api.GetTransactionStatus.FAILED) {
        throw new VotingRewardsError(
          VotingRewardsErrorCode.TransactionFailed,
          `Transaction failed: ${hash}`,
        );
      }
    }
    throw new VotingRewardsError(
      VotingRewardsErrorCode.TransactionTimeout,
      `Transaction not confirmed after ${retries} retries`,
    );
  }

  // ─── Backend-backed query methods ────────────────────────────────────────

  private async backendRequest<T>(path: string): Promise<T> {
    if (!this.config.backendUrl) {
      throw new VotingRewardsError(
        VotingRewardsErrorCode.SimulationFailed,
        `VotingRewardsClient.${path} requires config.backendUrl to be set`,
      );
    }
    return this.retry(async () => {
      const resp = await fetch(`${this.config.backendUrl}${path}`);
      if (!resp.ok) {
        throw new VotingRewardsError(
          VotingRewardsErrorCode.TransactionFailed,
          `Backend request failed: ${resp.status} ${resp.statusText}`,
        );
      }
      return resp.json() as Promise<T>;
    });
  }

  /**
   * Every epoch `address` earned a reward in, newest first, each carrying
   * the ready-to-submit proof the backend built from the published tree.
   */
  async getClaimableRewards(address: string): Promise<ClaimableReward[]> {
    const raw = await this.backendRequest<{
      data: {
        epoch_id: string;
        amount: string;
        merkle_proof: string[];
        claimed: boolean;
      }[];
    }>(`/voting-rewards/claims/${address}`);

    return raw.data.map((row) => ({
      epochId: BigInt(row.epoch_id),
      amount: BigInt(row.amount),
      merkleProof: row.merkle_proof,
      claimed: row.claimed,
    }));
  }

  /** Top earners for one epoch, as served by the backend's leaderboard endpoint. */
  async getEpochLeaderboard(
    epochId: bigint | number,
    limit = 20,
  ): Promise<{ address: string; amount: bigint; claimed: boolean }[]> {
    const raw = await this.backendRequest<{
      data: { claimant_address: string; amount: string; claimed: boolean }[];
    }>(`/voting-rewards/epochs/${epochId}/leaderboard?limit=${limit}`);

    return raw.data.map((row) => ({
      address: row.claimant_address,
      amount: BigInt(row.amount),
      claimed: row.claimed,
    }));
  }
}
