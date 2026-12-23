import {
  Contract,
  SorobanRpc,
  TransactionBuilder,
  BASE_FEE,
  Keypair,
  nativeToScVal,
  scValToNative,
  type xdr,
} from "@stellar/stellar-sdk";
import type { Network } from "./types";
import { getRpcUrl, getNetworkPassphrase } from "./network";

export interface WrapperConfig {
  wrapperAddress: string;
  network: Network;
  rpcUrl?: string;
  /** Optional funded classic account used for read-only simulation calls. */
  simulationAccount?: string;
}

/**
 * WrapperClient — interact with a deployed token-votes-wrapper contract.
 *
 * The wrapper allows any SEP-41 token to be used for governance by providing
 * a 1:1 deposit/withdraw mechanism with checkpoint-based voting power.
 */
export class WrapperClient {
  private readonly config: WrapperConfig;
  private readonly server: SorobanRpc.Server;
  private readonly contract: Contract;
  private readonly networkPassphrase: string;

  constructor(config: WrapperConfig) {
    this.config = config;
    const rpcUrl = getRpcUrl(config.network, config.rpcUrl);
    this.server = new SorobanRpc.Server(rpcUrl, { allowHttp: false });
    this.contract = new Contract(config.wrapperAddress);
    this.networkPassphrase = getNetworkPassphrase(config.network);
  }

  private readAccount(): string {
    return this.config.simulationAccount ?? this.config.wrapperAddress;
  }

  private async submit(
    signer: Keypair,
    fnName: string,
    ...args: xdr.ScVal[]
  ): Promise<string> {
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
    return result.hash;
  }

  private async submitWithSign(
    signerPublicKey: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
    fnName: string,
    ...args: xdr.ScVal[]
  ): Promise<string> {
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
    return result.hash;
  }

  private async simulate(fnName: string, ...args: xdr.ScVal[]): Promise<unknown> {
    const account = await this.server.getAccount(this.readAccount());
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(this.contract.call(fnName, ...args))
      .setTimeout(30)
      .build();
    const sim = await this.server.simulateTransaction(tx);
    if (!SorobanRpc.Api.isSimulationSuccess(sim)) {
      throw new Error("Simulation failed");
    }
    const val = sim.result?.retval;
    return val ? scValToNative(val) : null;
  }

  /**
   * Deposit underlying SEP-41 tokens and receive 1:1 wrapped voting tokens.
   */
  async deposit(signer: Keypair, amount: bigint): Promise<string> {
    const account = await this.server.getAccount(signer.publicKey());
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(
        this.contract.call(
          "deposit",
          nativeToScVal(signer.publicKey(), { type: "address" }),
          nativeToScVal(amount, { type: "i128" })
        )
      )
      .setTimeout(30)
      .build();

    const prepared = await this.server.prepareTransaction(tx);
    prepared.sign(signer);
    const result = await this.server.sendTransaction(prepared);
    return result.hash;
  }

  /** Wallet-signing variant of {@link deposit}. */
  async depositWithSign(
    signerPublicKey: string,
    amount: bigint,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "deposit",
      nativeToScVal(signerPublicKey, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    );
  }

  /**
   * Burn wrapped voting tokens and reclaim the underlying SEP-41 tokens.
   */
  async withdraw(signer: Keypair, amount: bigint): Promise<string> {
    const account = await this.server.getAccount(signer.publicKey());
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(
        this.contract.call(
          "withdraw",
          nativeToScVal(signer.publicKey(), { type: "address" }),
          nativeToScVal(amount, { type: "i128" })
        )
      )
      .setTimeout(30)
      .build();

    const prepared = await this.server.prepareTransaction(tx);
    prepared.sign(signer);
    const result = await this.server.sendTransaction(prepared);
    return result.hash;
  }

  /** Wallet-signing variant of {@link withdraw}. */
  async withdrawWithSign(
    signerPublicKey: string,
    amount: bigint,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "withdraw",
      nativeToScVal(signerPublicKey, { type: "address" }),
      nativeToScVal(amount, { type: "i128" }),
    );
  }

  /**
   * Delegate wrapped voting power to another address.
   */
  async delegate(signer: Keypair, delegatee: string): Promise<string> {
    const account = await this.server.getAccount(signer.publicKey());
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(
        this.contract.call(
          "delegate",
          nativeToScVal(signer.publicKey(), { type: "address" }),
          nativeToScVal(delegatee, { type: "address" })
        )
      )
      .setTimeout(30)
      .build();

    const prepared = await this.server.prepareTransaction(tx);
    prepared.sign(signer);
    const result = await this.server.sendTransaction(prepared);
    return result.hash;
  }

  /** Wallet-signing variant of {@link delegate}. */
  async delegateWithSign(
    signerPublicKey: string,
    delegatee: string,
    signUnsignedXdr: (xdr: string) => Promise<string>,
  ): Promise<string> {
    return this.submitWithSign(
      signerPublicKey,
      signUnsignedXdr,
      "delegate",
      nativeToScVal(signerPublicKey, { type: "address" }),
      nativeToScVal(delegatee, { type: "address" }),
    );
  }

  /** Lock `from`'s withdrawal until `endLedger`. Admin-only. */
  async lockWithdrawal(admin: Keypair, from: string, endLedger: number): Promise<string> {
    return this.submit(
      admin,
      "lock_withdrawal",
      nativeToScVal(admin.publicKey(), { type: "address" }),
      nativeToScVal(from, { type: "address" }),
      nativeToScVal(endLedger, { type: "u32" }),
    );
  }

  /**
   * Get current voting power for an address.
   */
  async getVotes(address: string): Promise<bigint> {
    const account = await this.server.getAccount(address);
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(
        this.contract.call(
          "get_votes",
          nativeToScVal(address, { type: "address" })
        )
      )
      .setTimeout(30)
      .build();
    const sim = await this.server.simulateTransaction(tx);
    if (!SorobanRpc.Api.isSimulationSuccess(sim)) {
      throw new Error("Simulation failed");
    }
    const val = sim.result?.retval;
    if (!val) return 0n;
    return BigInt((val as any).value ?? 0);
  }

  /**
   * Get the underlying token balance an address has deposited into the wrapper.
   * Unlike {@link getVotes}, this is not affected by delegation.
   */
  async getDepositorBalance(address: string): Promise<bigint> {
    const account = await this.server.getAccount(address);
    const tx = new TransactionBuilder(account, {
      fee: BASE_FEE,
      networkPassphrase: this.networkPassphrase,
    })
      .addOperation(
        this.contract.call(
          "get_depositor_balance",
          nativeToScVal(address, { type: "address" })
        )
      )
      .setTimeout(30)
      .build();
    const sim = await this.server.simulateTransaction(tx);
    if (!SorobanRpc.Api.isSimulationSuccess(sim)) {
      throw new Error("Simulation failed");
    }
    const val = sim.result?.retval;
    if (!val) return 0n;
    return BigInt((val as any).value ?? 0);
  }

  /** Get voting power for an address at a past ledger sequence. */
  async getPastVotes(account: string, ledger: number): Promise<bigint> {
    const value = await this.simulate(
      "get_past_votes",
      nativeToScVal(account, { type: "address" }),
      nativeToScVal(ledger, { type: "u32" }),
    );
    return value == null ? 0n : BigInt(value as bigint | number | string);
  }

  /** Get total wrapped supply at a past ledger sequence. */
  async getPastTotalSupply(ledger: number): Promise<bigint> {
    const value = await this.simulate(
      "get_past_total_supply",
      nativeToScVal(ledger, { type: "u32" }),
    );
    return value == null ? 0n : BigInt(value as bigint | number | string);
  }

  /** Get the delegatee for an account. */
  async getDelegate(account: string): Promise<string> {
    const value = await this.simulate(
      "get_delegate",
      nativeToScVal(account, { type: "address" }),
    );
    return String(value);
  }

  /** Get the underlying SEP-41 token address. */
  async underlyingToken(): Promise<string> {
    return String(await this.simulate("underlying_token"));
  }
}
