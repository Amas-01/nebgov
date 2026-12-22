# Treasury Yield Strategies

`contracts/treasury-strategies` is a governance-controlled allocation layer
that lets idle funds held by `contracts/treasury` earn yield through
whitelisted external protocols, instead of sitting unused.

The contract never custodies funds on its own authority: the treasury
multisig moves tokens in via `deposit`, and every withdrawal ultimately
settles back to that same treasury address.

## Adapter model

Yield sources are integrated behind a minimal trait so any external protocol
can be whitelisted without changing this contract:

```rust
trait StrategyAdapterTrait {
    fn adapter_deposit(env: Env, caller: Address, token: Address, amount: i128);
    fn adapter_withdraw(env: Env, caller: Address, token: Address, amount: i128) -> i128;
    fn adapter_balance(env: Env, token: Address) -> i128;
}
```

`contracts/treasury-strategies/src/adapters/mock_adapter.rs` ships a simple
fixed-APY simulated adapter used by tests and the simulation harness; a real
integration implements the same trait against a live protocol.

Each registered `Strategy` records:

- `adapter` — the whitelisted adapter contract address
- `token` — the asset it accepts
- `max_allocation_bps` — allocation cap (see below)
- `withdrawal_cooldown_ledgers` — delay before a requested withdrawal is claimable
- `active` — whether new deposits can route to it

## Governance controls

Access is split by role:

| Action                              | Caller                          |
| ------------------------------------ | -------------------------------- |
| `register_strategy` / `deactivate_strategy` | admin only                 |
| `deposit` / `request_withdrawal`     | treasury only                    |
| `claim_withdrawal`                   | permissionless, after cooldown   |

**Allocation caps.** Each strategy has a `max_allocation_bps` (out of
`10_000`) capping how much of the treasury's funds in its token it may hold.
At deposit time the treasury's funds are measured as:

```
treasury_funds = token.balance(treasury) + principal in strategies (this deposit included)
cap            = max_allocation_bps * treasury_funds / 10_000
```

`deposit` routes new funds to the active strategy with the lowest current
allocation for that token among those that stay within their cap, and rejects
the deposit (`AllocationCapExceeded`) when none does.

Both terms are read on-chain, so the base is the same whether the treasury
transfers the tokens inside `deposit` or moved them to this contract in an
earlier multisig transaction. Because the base includes what the treasury
still holds, the cap works with a single strategy and on the first deposit:
with one 5,000 bps strategy and a treasury holding 1,000,000, deposits are
accepted until that strategy holds 500,000. With several strategies, each is
capped independently against the same base, so two 3,000 bps strategies can
hold at most 300,000 each (60% of the treasury) in total.

Caps are checked only when funds are deposited. Later movements of the
treasury's balance (spending, new income) or adapter yield do not force
existing allocations back under the cap; they only change how much room the
next deposit has.

**Withdrawal cooldowns.** `request_withdrawal` (treasury-only) reserves an
amount from a strategy's allocation and records a `claimable_ledger` equal to
the current ledger plus that strategy's `withdrawal_cooldown_ledgers`.
`claim_withdrawal` is permissionless but reverts with
`WithdrawalNotYetClaimable` until that ledger is reached, and
`WithdrawalAlreadyClaimed` if already claimed — funds actually leave the
adapter and land back at the treasury only at claim time.

Deactivating a strategy (`deactivate_strategy`) stops it from receiving new
deposits but does not withdraw existing funds; outstanding allocations still
go through the normal request/claim flow.
