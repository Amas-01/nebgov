import {
  BASE_FEE,
  Contract,
  Keypair,
  SorobanRpc,
  TransactionBuilder,
  nativeToScVal,
  scValToNative,
  type xdr,
} from "@stellar/stellar-sdk";
import type {
  ConvictionProposal,
  ConvictionSnapshot,
  ConvictionStake,
  ConvictionVotingConfig,
} from "./types";
import { parseConvictionVotingError } from "./errors";
import { getRpcUrl, getNetworkPassphrase } from "./network";

export class ConvictionVotingClient {
  private readonly server: SorobanRpc.Server;
  private readonly contract: Contract;
  private readonly passphrase: string;

  constructor(private readonly config: ConvictionVotingConfig) {
    this.server = new SorobanRpc.Server(getRpcUrl(config.network, config.rpcUrl));
    this.contract = new Contract(config.convictionVotingAddress);
    this.passphrase = getNetworkPassphrase(config.network);
  }

  async updateConfig(
    admin: Keypair,
    decayBps: number,
    maxRatioBps: number,
    minThresholdConviction: bigint,
    weightBps: number,
  ): Promise<string> {
    return (await this.submit(
      admin,
      "update_config",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(decayBps, { type: "u32" }),
      nativeToScVal(maxRatioBps, { type: "u32" }),
      nativeToScVal(minThresholdConviction, { type: "i128" }),
      nativeToScVal(weightBps, { type: "u32" }),
    )).hash;
  }

  async setAdmin(admin: Keypair, newAdmin: string): Promise<string> {
    return (await this.submit(
      admin,
      "set_admin",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(newAdmin, { type: "address" }),
    )).hash;
  }

  async createProposal(
    proposer: Keypair,
    target: string,
    fnName: string,
    calldata: Buffer,
    requestedAmount: bigint,
  ): Promise<number> {
    const result = await this.submit(
      proposer,
      "create_proposal",
      nativeToScVal(proposer.publicKey(), { type: "address" }),
      nativeToScVal(target, { type: "address" }),
      nativeToScVal(fnName, { type: "symbol" }),
      nativeToScVal(calldata, { type: "bytes" }),
      nativeToScVal(requestedAmount, { type: "i128" }),
    );
    return Number(scValToNative(result.returnValue!));
  }

  /** Wallet-signing variant of {@link createProposal}. */
  async createProposalWithSign(
    proposerPublicKey: string,
    target: string,
    fnName: string,
    calldata: Buffer,
    requestedAmount: bigint,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<number> {
    const result = await this.submitWithSign(
      proposerPublicKey,
      signUnsignedXdr,
      "create_proposal",
      nativeToScVal(proposerPublicKey, { type: "address" }),
      nativeToScVal(target, { type: "address" }),
      nativeToScVal(fnName, { type: "symbol" }),
      nativeToScVal(calldata, { type: "bytes" }),
      nativeToScVal(requestedAmount, { type: "i128" }),
    );
    return Number(scValToNative(result.returnValue!));
  }

  /** Cancel an unexecuted proposal as its proposer or the module admin. */
  async cancelProposal(caller: Keypair, proposalId: number): Promise<string> {
    return (await this.submit(
      caller,
      "cancel_proposal",
      nativeToScVal(caller.publicKey(), { type: "address" }),
      nativeToScVal(proposalId, { type: "u64" }),
    )).hash;
  }

  /** Wallet-signing variant of {@link cancelProposal}. */
  async cancelProposalWithSign(
    callerPublicKey: string,
    proposalId: number,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return (await this.submitWithSign(
      callerPublicKey,
      signUnsignedXdr,
      "cancel_proposal",
      nativeToScVal(callerPublicKey, { type: "address" }),
      nativeToScVal(proposalId, { type: "u64" }),
    )).hash;
  }

  async stake(staker: Keypair, proposalId: number, amount: bigint): Promise<string> {
    return (await this.submit(
      staker,
      "stake",
      nativeToScVal(staker.publicKey(), { type: "address" }),
      nativeToScVal(proposalId, { type: "u64" }),
      nativeToScVal(amount, { type: "i128" }),
    )).hash;
  }

  async withdrawStake(staker: Keypair): Promise<string> {
    return (await this.submit(
      staker,
      "withdraw_stake",
      nativeToScVal(staker.publicKey(), { type: "address" }),
    )).hash;
  }

  async checkpointConviction(
    caller: Keypair,
    proposalId: number,
  ): Promise<{ conviction: bigint; executed: boolean }> {
    const result = await this.submit(
      caller,
      "checkpoint_conviction",
      nativeToScVal(proposalId, { type: "u64" }),
    );
    const conviction = BigInt(scValToNative(result.returnValue!));
    const proposal = await this.getProposal(proposalId);
    return { conviction, executed: proposal.executed };
  }

  async stakeWithSign(
    signerPublicKey: string,
    proposalId: number,
    amount: bigint,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return (await this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "stake",
      nativeToScVal(signerPublicKey, { type: "address" }),
      nativeToScVal(proposalId, { type: "u64" }),
      nativeToScVal(amount, { type: "i128" }),
    )).hash;
  }

  async withdrawStakeWithSign(
    signerPublicKey: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return (await this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "withdraw_stake",
      nativeToScVal(signerPublicKey, { type: "address" }),
    )).hash;
  }

  async checkpointConvictionWithSign(
    signerPublicKey: string,
    proposalId: number,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<{ conviction: bigint; executed: boolean }> {
    const result = await this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "checkpoint_conviction",
      nativeToScVal(proposalId, { type: "u64" }),
    );
    const conviction = BigInt(scValToNative(result.returnValue!));
    const proposal = await this.getProposal(proposalId);
    return { conviction, executed: proposal.executed };
  }

  async getProposal(proposalId: number): Promise<ConvictionProposal> {
    const native = await this.simulate(
      "get_proposal",
      nativeToScVal(proposalId, { type: "u64" }),
    ) as Record<string, unknown>;
    return {
      id: BigInt(String(native.id)),
      proposer: String(native.proposer),
      target: String(native.target),
      fnName: String(native.fn_name),
      calldata: native.calldata as Buffer | Uint8Array,
      requestedAmount: BigInt(String(native.requested_amount)),
      createdLedger: Number(native.created_ledger),
      conviction: BigInt(String(native.conviction)),
      lastUpdatedLedger: Number(native.last_updated_ledger),
      executed: Boolean(native.executed),
      cancelled: Boolean(native.cancelled),
    };
  }

  /** Return a paginated slice of current stakes for a proposal. */
  async getStakes(proposalId: number, offset: number, limit: number): Promise<ConvictionStake[]> {
    const native = await this.simulate(
      "get_stakes",
      nativeToScVal(proposalId, { type: "u64" }),
      nativeToScVal(offset, { type: "u64" }),
      nativeToScVal(limit, { type: "u64" }),
    ) as Array<Record<string, unknown>>;
    return native.map((stake) => ({
      staker: String(stake.staker),
      proposalId: BigInt(String(stake.proposal_id)),
      amount: BigInt(String(stake.amount)),
    }));
  }

  async getRequiredThreshold(requestedAmount: bigint): Promise<bigint> {
    return BigInt(String(await this.simulate(
      "get_required_threshold",
      nativeToScVal(requestedAmount, { type: "i128" }),
    )));
  }

  async getConvictionHistory(proposalId: number): Promise<ConvictionSnapshot[]> {
    if (!this.config.indexerUrl) throw new Error("indexerUrl is required");
    const response = await fetch(
      `${this.config.indexerUrl}/conviction/proposals/${proposalId}/conviction-history`,
    );
    if (!response.ok) throw new Error(`Indexer request failed: ${response.status}`);
    const json = await response.json() as { data: Array<Record<string, unknown>> };
    return json.data.map((row) => ({
      proposalId: BigInt(String(row.proposal_id)),
      ledger: Number(row.ledger),
      conviction: BigInt(String(row.conviction)),
    }));
  }

  private async submit(signer: Keypair, fn: string, ...args: xdr.ScVal[]) {
    const account = await this.server.getAccount(signer.publicKey());
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.passphrase,
    }).addOperation(this.contract.call(fn, ...args)).setTimeout(30).build();
    const prepared = await this.server.prepareTransaction(tx);
    prepared.sign(signer);
    const sent = await this.server.sendTransaction(prepared);
    if (sent.status === "ERROR") throw parseConvictionVotingError(sent as any);
    for (let attempt = 0; attempt < 20; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 1_000));
      const status = await this.server.getTransaction(sent.hash);
      if (status.status === SorobanRpc.Api.GetTransactionStatus.SUCCESS) {
        return { hash: sent.hash, ...status };
      }
      if (status.status === SorobanRpc.Api.GetTransactionStatus.FAILED) {
        throw parseConvictionVotingError(status as any);
      }
    }
    throw parseConvictionVotingError("Transaction confirmation timed out");
  }

  private async submitWithSign(
    signerPublicKey: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
    fn: string,
    ...args: xdr.ScVal[]
  ) {
    const account = await this.server.getAccount(signerPublicKey);
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.passphrase,
    }).addOperation(this.contract.call(fn, ...args)).setTimeout(30).build();
    const prepared = await this.server.prepareTransaction(tx);
    const signedXdr = await signUnsignedXdr(prepared.toXDR());
    const signed = TransactionBuilder.fromXDR(signedXdr, this.passphrase);
    const sent = await this.server.sendTransaction(signed);
    if (sent.status === "ERROR") throw parseConvictionVotingError(sent as any);
    for (let attempt = 0; attempt < 20; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 1_000));
      const status = await this.server.getTransaction(sent.hash);
      if (status.status === SorobanRpc.Api.GetTransactionStatus.SUCCESS) {
        return { hash: sent.hash, ...status };
      }
      if (status.status === SorobanRpc.Api.GetTransactionStatus.FAILED) {
        throw parseConvictionVotingError(status as any);
      }
    }
    throw parseConvictionVotingError("Transaction confirmation timed out");
  }

  private async simulate(fn: string, ...args: xdr.ScVal[]): Promise<unknown> {
    const source = this.config.simulationAccount ?? this.config.convictionVotingAddress!;
    const account = await this.server.getAccount(source);
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.passphrase,
    }).addOperation(this.contract.call(fn, ...args)).setTimeout(30).build();
    const result = await this.server.simulateTransaction(tx);
    if (SorobanRpc.Api.isSimulationError(result) || !result.result?.retval) {
      throw parseConvictionVotingError(result as any);
    }
    return scValToNative(result.result.retval);
  }
}
