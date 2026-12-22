#![no_std]

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, token, Address, Env, Symbol,
    Vec,
};

const PERSISTENT_TTL_LEDGERS: u32 = 6_307_200;

/// Error codes returned by the token-votes wrapper.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WrapperError {
    AlreadyInitialized = 1,
    InvalidAmount = 2,
    NotAdmin = 3,
    WithdrawalLocked = 4,
    InsufficientBalance = 5,
    /// The requested ledger is in the future.
    FutureLedger = 6,
}

/// A voting power checkpoint at a specific ledger sequence.
#[contracttype]
#[derive(Clone)]
pub struct Checkpoint {
    pub ledger: u32,
    pub votes: i128,
}

#[contracttype]
pub enum DataKey {
    Delegate(Address),                    // delegator -> delegatee
    Checkpoints(Address),                 // account -> Vec<Checkpoint>
    TotalCheckpoints,                     // global total supply checkpoints
    UnderlyingToken,                      // SEP-41 token being wrapped
    Admin,
    MaxLockLedgers,                       // max end_ledger - current_ledger for lock_withdrawal
    LockedUntil(Address),                 // address -> ledger until which withdrawal is locked
    DepositorBalance(Address),            // depositor -> wrapped token balance
}

#[contract]
pub struct TokenVotesWrapperContract;

impl TokenVotesWrapperContract {
    /// Extend TTL for a persistent data key to prevent archival.
    fn extend_ttl(env: &Env, key: &DataKey) {
        if env.storage().persistent().has(key) {
            env.storage()
                .persistent()
                .extend_ttl(key, PERSISTENT_TTL_LEDGERS, PERSISTENT_TTL_LEDGERS);
        }
    }

    /// Binary search: find checkpoint votes at or before `ledger`.
    fn get_checkpoint_at(checkpoints: &Vec<Checkpoint>, ledger: u32) -> i128 {
        if checkpoints.is_empty() {
            return 0;
        }
        let mut lo: u32 = 0;
        let mut hi: u32 = checkpoints.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            // `mid < hi <= len`, so the index is always in bounds.
            let cp: Checkpoint = checkpoints.get(mid).unwrap();
            if cp.ledger <= ledger {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo == 0 {
            return 0;
        }
        // `lo` is at least 1 and at most `len`, so `lo - 1` is always in bounds.
        let cp: Checkpoint = checkpoints.get(lo - 1).unwrap();
        cp.votes
    }

    /// Upsert checkpoint: if the last checkpoint is at the current ledger, update it;
    /// otherwise push a new one.
    fn write_checkpoint(env: &Env, checkpoints: &mut Vec<Checkpoint>, new_votes: i128) {
        let ledger = env.ledger().sequence();
        if let Some(last) = checkpoints.last() {
            let last_cp: Checkpoint = last;
            if last_cp.ledger == ledger {
                let idx = checkpoints.len() - 1;
                checkpoints.set(
                    idx,
                    Checkpoint {
                        ledger,
                        votes: new_votes,
                    },
                );
                return;
            }
        }
        checkpoints.push_back(Checkpoint {
            ledger,
            votes: new_votes,
        });
    }

    /// Move `delta` votes from `src` to `dst` in per-account checkpoints.
    fn move_voting_power(env: &Env, src: Option<&Address>, dst: Option<&Address>, delta: i128) {
        if delta == 0 {
            return;
        }
        if let Some(src_addr) = src {
            let key = DataKey::Checkpoints(src_addr.clone());
            let mut cps: Vec<Checkpoint> = env
                .storage()
                .persistent()
                .get(&key)
                .unwrap_or_else(|| Vec::new(env));
            let current = if cps.is_empty() {
                0
            } else {
                cps.last().map(|c: Checkpoint| c.votes).unwrap_or(0)
            };
            Self::write_checkpoint(env, &mut cps, current - delta);
            env.storage()
                .persistent()
                .set(&key, &cps);
            Self::extend_ttl(env, &key);
        }
        if let Some(dst_addr) = dst {
            let key = DataKey::Checkpoints(dst_addr.clone());
            let mut cps: Vec<Checkpoint> = env
                .storage()
                .persistent()
                .get(&key)
                .unwrap_or_else(|| Vec::new(env));
            let current = if cps.is_empty() {
                0
            } else {
                cps.last().map(|c: Checkpoint| c.votes).unwrap_or(0)
            };
            Self::write_checkpoint(env, &mut cps, current + delta);
            env.storage()
                .persistent()
                .set(&key, &cps);
            Self::extend_ttl(env, &key);
        }
    }

    fn get_depositor_balance_internal(env: &Env, depositor: Address) -> i128 {
        let key = DataKey::DepositorBalance(depositor);
        let balance = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(0);
        Self::extend_ttl(env, &key);
        balance
    }

    fn set_depositor_balance(env: &Env, depositor: Address, balance: i128) {
        let key = DataKey::DepositorBalance(depositor);
        env.storage()
            .persistent()
            .set(&key, &balance);
        Self::extend_ttl(env, &key);
    }

    /// Core deposit/wrap logic: transfer underlying → contract, update depositor
    /// balance, update voting-power checkpoints, update total supply.
    fn do_deposit_logic(env: &Env, from: &Address, amount: i128) {
        let underlying: Address = env
            .storage()
            .instance()
            .get(&DataKey::UnderlyingToken)
            .unwrap_or_else(|| env.panic_with_error(WrapperError::NotInitialized));

        let underlying_client = token::Client::new(env, &underlying);
        underlying_client.transfer(from, &env.current_contract_address(), &amount);

        let current_balance = Self::get_depositor_balance_internal(env, from.clone());
        Self::set_depositor_balance(env, from.clone(), current_balance + amount);

        let delegate_key = DataKey::Delegate(from.clone());
        let delegatee: Address = env
            .storage()
            .persistent()
            .get(&delegate_key)
            .unwrap_or(from.clone());
        Self::extend_ttl(env, &delegate_key);
        Self::move_voting_power(env, None, Some(&delegatee), amount);

        let total_key = DataKey::TotalCheckpoints;
        let mut total_cps: Vec<Checkpoint> = env
            .storage()
            .persistent()
            .get(&total_key)
            .unwrap_or_else(|| Vec::new(env));
        let current_total = total_cps.last().map(|c: Checkpoint| c.votes).unwrap_or(0);
        Self::write_checkpoint(env, &mut total_cps, current_total + amount);
        env.storage()
            .persistent()
            .set(&total_key, &total_cps);
        Self::extend_ttl(env, &total_key);
    }

    /// Core withdraw/unwrap logic: validate lock + balance, update depositor
    /// balance, update voting-power checkpoints, update total supply, transfer
    /// underlying back to caller.
    fn do_withdraw_logic(env: &Env, from: &Address, amount: i128) {
        let lock_key = DataKey::LockedUntil(from.clone());
        let locked_until: u32 = env
            .storage()
            .persistent()
            .get(&lock_key)
            .unwrap_or(0);
        if env.ledger().sequence() <= locked_until {
            env.panic_with_error(WrapperError::WithdrawalLocked);
        }
        Self::extend_ttl(env, &lock_key);

        let delegate_key = DataKey::Delegate(from.clone());
        let delegatee: Address = env
            .storage()
            .persistent()
            .get(&delegate_key)
            .unwrap_or(from.clone());
        Self::extend_ttl(env, &delegate_key);

        let current_balance = Self::get_depositor_balance_internal(env, from.clone());
        if amount > current_balance {
            env.panic_with_error(WrapperError::InsufficientBalance);
        }
        Self::set_depositor_balance(env, from.clone(), current_balance - amount);

        Self::move_voting_power(env, Some(&delegatee), None, amount);

        let total_key = DataKey::TotalCheckpoints;
        let mut total_cps: Vec<Checkpoint> = env
            .storage()
            .persistent()
            .get(&total_key)
            .unwrap_or_else(|| Vec::new(env));
        let current_total = total_cps.last().map(|c: Checkpoint| c.votes).unwrap_or(0);
        Self::write_checkpoint(env, &mut total_cps, current_total - amount);
        env.storage()
            .persistent()
            .set(&total_key, &total_cps);
        Self::extend_ttl(env, &total_key);

        let underlying: Address = env
            .storage()
            .instance()
            .get(&DataKey::UnderlyingToken)
            .unwrap_or_else(|| env.panic_with_error(WrapperError::NotInitialized));
        let underlying_client = token::Client::new(env, &underlying);
        underlying_client.transfer(&env.current_contract_address(), from, &amount);
    }
}

#[contractimpl]
impl TokenVotesWrapperContract {
    /// Initialize with the underlying SEP-41 token, admin, and max lock ledgers.
    ///
    /// `max_lock_ledgers` defines the maximum number of ledgers into the future
    /// that `lock_withdrawal` may set `LockedUntil` for. This prevents admins from
    /// permanently locking users' tokens — once the ledger passes `now + max_lock_ledgers`,
    /// the lock automatically expires.
    pub fn initialize(
        env: Env,
        admin: Address,
        underlying_token: Address,
        max_lock_ledgers: u32,
    ) {
        admin.require_auth();
        if env.storage().instance().get::<_, Address>(&DataKey::Admin).is_some() {
            env.panic_with_error(WrapperError::AlreadyInitialized);
        }
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&DataKey::UnderlyingToken, &underlying_token);
        env.storage()
            .instance()
            .set(&DataKey::MaxLockLedgers, &max_lock_ledgers);
    }

    /// Update the maximum number of ledgers into the future that
    /// `lock_withdrawal` may set `LockedUntil` for.
    ///
    /// The new value must be > 0 and the resulting lock end_ledger
    /// (when combined with `now`) must not exceed `u32::MAX`.
    pub fn update_max_lock_ledgers(env: Env, new_max: u32) {
        admin.require_auth();
        let current_max: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockLedgers)
            .unwrap_or(0);
        if new_max == 0 || new_max <= current_max {
            env.panic_with_error(WrapperError::InvalidAmount);
        }
        env.storage().instance().set(&DataKey::MaxLockLedgers, &new_max);
    }

    /// Deposit `amount` of the underlying SEP-41 token and receive 1:1 wrapped voting tokens.
    /// Automatically self-delegates if the depositor has no delegatee set.
    pub fn deposit(env: Env, from: Address, amount: i128) {
        from.require_auth();
        if amount <= 0 {
            env.panic_with_error(WrapperError::InvalidAmount);
        }
        Self::do_deposit_logic(&env, &from, amount);
        env.events().publish(
            (Symbol::new(&env, "Wrapped"), from.clone()),
            (from, amount),
        );
    }

    /// Wrap `amount` of the underlying SEP-41 token into 1:1 voting-weighted
    /// wrapped tokens.  Emits a `Wrapped` event so indexers and frontends can
    /// track wrapped-supply and voting-power changes.
    pub fn wrap(env: Env, caller: Address, amount: i128) {
        caller.require_auth();
        if amount <= 0 {
            env.panic_with_error(WrapperError::InvalidAmount);
        }
        Self::do_deposit_logic(&env, &caller, amount);
        env.events().publish(
            (Symbol::new(&env, "Wrapped"), caller.clone()),
            (caller, amount),
        );
    }

    /// Burn wrapped voting tokens and return underlying SEP-41 tokens.
    /// Reverts if the caller is locked (has voting power in an active proposal).
    pub fn withdraw(env: Env, from: Address, amount: i128) {
        from.require_auth();
        if amount <= 0 {
            env.panic_with_error(WrapperError::InvalidAmount);
        }
        Self::do_withdraw_logic(&env, &from, amount);
        env.events().publish(
            (Symbol::new(&env, "Unwrapped"), from.clone()),
            (from, amount),
        );
    }

    /// Unwrap `amount` of wrapped tokens back to the underlying SEP-41 token.
    /// Reverts if the caller is locked (has voting power in an active proposal).
    /// Emits an `Unwrapped` event so indexers and frontends can track
    /// wrapped-supply and voting-power changes.
    pub fn unwrap(env: Env, caller: Address, amount: i128) {
        caller.require_auth();
        if amount <= 0 {
            env.panic_with_error(WrapperError::InvalidAmount);
        }
        Self::do_withdraw_logic(&env, &caller, amount);
        env.events().publish(
            (Symbol::new(&env, "Unwrapped"), caller.clone()),
            (caller, amount),
        );
    }

    /// Delegate voting power to another address.
    pub fn delegate(env: Env, delegator: Address, delegatee: Address) {
        delegator.require_auth();

        let old_delegatee: Address = env
            .storage()
            .persistent()
            .get(&DataKey::Delegate(delegator.clone()))
            .unwrap_or(delegator.clone());

        let balance = Self::get_depositor_balance_internal(&env, delegator.clone());

        env.storage()
            .persistent()
            .set(&DataKey::Delegate(delegator.clone()), &delegatee);
        let delegate_key = DataKey::Delegate(delegator.clone());
        Self::extend_ttl(&env, &delegate_key);

        if old_delegatee != delegatee {
            Self::move_voting_power(&env, Some(&old_delegatee), Some(&delegatee), balance);
        }

        env.events().publish(
            (symbol_short!("delegate"), delegator),
            (old_delegatee, delegatee),
        );
    }

    /// Lock withdrawal for `from` until `end_ledger`.
    /// Called by an authorized governor contract when a proposal is active.
    /// If a lock already exists, extends it to the maximum of current and new end_ledger.
    ///
    /// The `end_ledger` must not be more than `max_lock_ledgers` ledgers in the future
    /// from the current block. This ensures users' underlying tokens can always eventually
    /// be withdrawn — the lock is meant to be temporary (e.g., for an active vote),
    /// not permanent. Without this bound, an admin could lock users' tokens indefinitely
    /// with no way to undo it.
    pub fn lock_withdrawal(env: Env, caller: Address, from: Address, end_ledger: u32) {
        caller.require_auth();
        // Only the admin (governor) can call this
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(WrapperError::NotInitialized));
        if caller != admin {
            env.panic_with_error(WrapperError::NotAdmin);
        }

        let max_lock_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockLedgers)
            .unwrap_or(0);
        let current_ledger = env.ledger().sequence();
        // Reject end_ledger that is too far in the future:
        // end_ledger must be <= current_ledger + max_lock_ledgers
        if end_ledger.saturating_sub(current_ledger) > max_lock_ledgers {
            env.panic_with_error(WrapperError::InvalidAmount);
        }

        let current_lock: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::LockedUntil(from.clone()))
            .unwrap_or(0);
        let extended_ledger = end_ledger.max(current_lock);

        env.storage()
            .persistent()
            .set(&DataKey::LockedUntil(from.clone()), &extended_ledger);
        Self::extend_ttl(&env, &DataKey::LockedUntil(from.clone()));
        env.events().publish(
            (symbol_short!("lock_wd"),),
            (from, extended_ledger, env.ledger().sequence()),
        );
    }

    // --- VotesTrait compatible methods (for GovernorClient cross-contract calls) ---

    /// Get current voting power (latest checkpoint) for an account.
    pub fn get_votes(env: Env, account: Address) -> i128 {
        let key = DataKey::Checkpoints(account.clone());
        let cps: Vec<Checkpoint> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::extend_ttl(&env, &key);
        cps.last().map(|c: Checkpoint| c.votes).unwrap_or(0)
    }

    /// Get snapshot voting power at a past ledger.
    pub fn get_past_votes(env: Env, account: Address, ledger: u32) -> i128 {
        if ledger > env.ledger().sequence() {
            env.panic_with_error(WrapperError::FutureLedger);
        }
        let key = DataKey::Checkpoints(account);
        let cps: Vec<Checkpoint> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::extend_ttl(&env, &key);
        Self::get_checkpoint_at(&cps, ledger)
    }

    /// Get total wrapped token supply at a past ledger.
    pub fn get_past_total_supply(env: Env, ledger: u32) -> i128 {
        if ledger > env.ledger().sequence() {
            env.panic_with_error(WrapperError::FutureLedger);
        }
        let key = DataKey::TotalCheckpoints;
        let cps: Vec<Checkpoint> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::extend_ttl(&env, &key);
        Self::get_checkpoint_at(&cps, ledger)
    }

    /// Get the delegatee for an account.
    pub fn get_delegate(env: Env, account: Address) -> Address {
        let key = DataKey::Delegate(account.clone());
        let delegate = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(account);
        Self::extend_ttl(&env, &key);
        delegate
    }

    /// Get the wrapped balance deposited by an account.
    pub fn get_depositor_balance(env: Env, account: Address) -> i128 {
        Self::get_depositor_balance_internal(&env, account)
    }

    /// Get the underlying SEP-41 token address.
    pub fn underlying_token(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::UnderlyingToken)
            .unwrap_or_else(|| env.panic_with_error(WrapperError::NotInitialized))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soroban_sdk::{
        testutils::{Address as _, Events as _, Ledger as _},
        Env,
    };

    #[test]
    fn test_deposit_and_withdraw() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        // Register a real SAC for underlying token
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        let sac_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
        sac_client.mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);

        // Deposit
        wrapper.deposit(&user, &500_i128);
        assert_eq!(wrapper.get_votes(&user), 500);

        // Check past supply
        env.ledger().with_mut(|l| l.sequence_number += 1);
        assert_eq!(wrapper.get_past_total_supply(&0), 500);
    }

    #[test]
    fn test_delegate_moves_voting_power() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let delegatee = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);
        wrapper.deposit(&user, &500_i128);

        // Delegate to another address
        wrapper.delegate(&user, &delegatee);
        assert_eq!(wrapper.get_votes(&delegatee), 500);
        assert_eq!(wrapper.get_votes(&user), 0);
    }

    #[test]
    fn test_redelegate_moves_only_depositor_balance() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user1 = Address::generate(&env);
        let user2 = Address::generate(&env);
        let delegatee = Address::generate(&env);
        let new_delegatee = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        let token_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
        token_client.mint(&user1, &100_i128);
        token_client.mint(&user2, &900_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);

        wrapper.deposit(&user1, &100_i128);
        wrapper.deposit(&user2, &900_i128);
        wrapper.delegate(&user1, &delegatee);
        wrapper.delegate(&user2, &delegatee);

        assert_eq!(wrapper.get_votes(&delegatee), 1000);

        wrapper.delegate(&user1, &new_delegatee);

        assert_eq!(wrapper.get_votes(&delegatee), 900);
        assert_eq!(wrapper.get_votes(&new_delegatee), 100);
        assert_eq!(wrapper.get_depositor_balance(&user1), 100);
        assert_eq!(wrapper.get_depositor_balance(&user2), 900);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #5)")]
    fn test_withdraw_rejects_overdraw_from_shared_delegatee() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user1 = Address::generate(&env);
        let user2 = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        let token_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
        token_client.mint(&user1, &100_i128);
        token_client.mint(&user2, &900_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);

        wrapper.deposit(&user1, &100_i128);
        wrapper.deposit(&user2, &900_i128);
        wrapper.delegate(&user2, &user1);

        assert_eq!(wrapper.get_votes(&user1), 1000);

        env.ledger().with_mut(|l| l.sequence_number += 1);
        wrapper.withdraw(&user1, &500_i128);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #4)")]
    fn test_withdraw_locked() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);
        wrapper.deposit(&user, &500_i128);

        // Lock withdrawal until ledger 1000
        wrapper.lock_withdrawal(&admin, &user, &1000_u32);

        // Should panic
        wrapper.withdraw(&user, &500_i128);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #4)")]
    fn test_lock_withdrawal_does_not_shorten_existing_lock() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);
        wrapper.deposit(&user, &500_i128);

        wrapper.lock_withdrawal(&admin, &user, &2000_u32);
        wrapper.lock_withdrawal(&admin, &user, &1500_u32);

        env.ledger().with_mut(|l| l.sequence_number = 1600);
        wrapper.withdraw(&user, &500_i128);
    }

    // --- Event-emission tests for wrap() / unwrap() (issue #530) ---

    #[test]
    fn test_wrap_emits_wrapped_event() {
        use soroban_sdk::{Symbol, TryIntoVal as _};

        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);

        wrapper.wrap(&user, &500_i128);

        // Collect events emitted by the wrapper contract.
        let all_events = env.events().all();
        let mut wrapper_events = soroban_sdk::Vec::new(&env);
        for e in all_events.iter() {
            if e.0 == wrapper_id {
                wrapper_events.push_back(e);
            }
        }
        assert!(!wrapper_events.is_empty(), "expected at least one wrapper event");

        let last = wrapper_events.last().unwrap();

        // topic[0] must be the symbol "Wrapped"
        let topic_0: Result<Symbol, _> = last.1.get(0).unwrap().try_into_val(&env);
        assert!(topic_0.is_ok(), "topic[0] is not a Symbol");
        assert_eq!(topic_0.unwrap(), Symbol::new(&env, "Wrapped"));

        // topic[1] must be the caller address
        let topic_1: Result<Address, _> = last.1.get(1).unwrap().try_into_val(&env);
        assert_eq!(topic_1.unwrap(), user.clone());

        // data must be (caller, amount)
        let data: (Address, i128) = last.2.try_into_val(&env).unwrap();
        assert_eq!(data.0, user);
        assert_eq!(data.1, 500_i128);

        // sanity-check: voting power was credited
        assert_eq!(wrapper.get_votes(&user), 500);
    }

    #[test]
    fn test_unwrap_emits_unwrapped_event() {
        use soroban_sdk::{Symbol, TryIntoVal as _};

        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);

        // First wrap some tokens, then advance ledger and unwrap a portion.
        wrapper.wrap(&user, &500_i128);
        env.ledger().with_mut(|l| l.sequence_number += 1);
        wrapper.unwrap(&user, &300_i128);

        // Collect events emitted by the wrapper contract.
        let all_events = env.events().all();
        let mut wrapper_events = soroban_sdk::Vec::new(&env);
        for e in all_events.iter() {
            if e.0 == wrapper_id {
                wrapper_events.push_back(e);
            }
        }
        assert!(!wrapper_events.is_empty(), "expected at least one wrapper event");

        let last = wrapper_events.last().unwrap();

        // topic[0] must be the symbol "Unwrapped"
        let topic_0: Result<Symbol, _> = last.1.get(0).unwrap().try_into_val(&env);
        assert!(topic_0.is_ok(), "topic[0] is not a Symbol");
        assert_eq!(topic_0.unwrap(), Symbol::new(&env, "Unwrapped"));

        // topic[1] must be the caller address
        let topic_1: Result<Address, _> = last.1.get(1).unwrap().try_into_val(&env);
        assert_eq!(topic_1.unwrap(), user.clone());

        // data must be (caller, amount)
        let data: (Address, i128) = last.2.try_into_val(&env).unwrap();
        assert_eq!(data.0, user);
        assert_eq!(data.1, 300_i128);

        // sanity-check: remaining voting power
        assert_eq!(wrapper.get_votes(&user), 200);
    }

    #[test]
    fn test_underlying_token_before_initialize_returns_typed_error() {
        let env = Env::default();
        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);

        assert!(matches!(
            wrapper.try_underlying_token(),
            Err(Ok(WrapperError::NotInitialized))
        ));
    }

    #[test]
    fn test_deposit_before_initialize_returns_typed_error() {
        let env = Env::default();
        env.mock_all_auths();

        let user = Address::generate(&env);
        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);

        assert!(matches!(
            wrapper.try_deposit(&user, &100_i128),
            Err(Ok(WrapperError::NotInitialized))
        ));
    }

    #[test]
    fn test_lock_withdrawal_before_initialize_returns_typed_error() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);

        assert!(matches!(
            wrapper.try_lock_withdrawal(&admin, &user, &1000_u32),
            Err(Ok(WrapperError::NotInitialized))
        ));
    }

    #[test]
    fn test_get_past_votes_rejects_future_ledger() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);
        wrapper.deposit(&user, &100_i128);

        let current = env.ledger().sequence();
        let err = wrapper
            .try_get_past_votes(&user, &(current + 1))
            .unwrap_err()
            .unwrap();
        assert_eq!(err, WrapperError::FutureLedger.into());
    }

    #[test]
    fn test_get_past_total_supply_rejects_future_ledger() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);

        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();
        soroban_sdk::token::StellarAssetClient::new(&env, &token_addr).mint(&user, &1000_i128);

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr);
        wrapper.deposit(&user, &100_i128);

        let current = env.ledger().sequence();
        let err = wrapper
            .try_get_past_total_supply(&(current + 1))
            .unwrap_err()
            .unwrap();
        assert_eq!(err, WrapperError::FutureLedger.into());
    }

    #[test]
    fn test_initialize_with_max_lock_ledgers() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        // 1000 ledgers ~ 5000 seconds ~ ~1.4 hours at 5s/block
        wrapper.initialize(&admin, &token_addr, &1000_u32);

        let max: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockLedgers)
            .unwrap_or(0);
        assert_eq!(max, 1000);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #2)")]
    fn test_initialize_with_zero_max_lock_ledgers() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr, &0_u32);
    }

    #[test]
    fn test_update_max_lock_ledgers() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr, &100_u32);

        // Admin can update the max lock ledgers
        wrapper.update_max_lock_ledgers(&env, &200_u32);

        let max: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockLedgers)
            .unwrap_or(0);
        assert_eq!(max, 200);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #2)")]
    fn test_update_max_lock_ledgers_rejects_zero() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        wrapper.initialize(&admin, &token_addr, &100_u32);

        // Cannot set max to 0
        wrapper.update_max_lock_ledgers(&env, &0_u32);
    }

    #[test]
    fn test_lock_withdrawal_rejects_too_future() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        // max_lock_ledgers = 100
        wrapper.initialize(&admin, &token_addr, &100_u32);

        // Current ledger is 0, so end_ledger > 0 + 100 = 101 should be rejected
        // end_ledger = 200 is 200 ledgers in the future, exceeding max of 100
        wrapper.lock_withdrawal(&admin, &user, &200_u32);
    }

    #[test]
    fn test_lock_withdrawal_within_bounds() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        // max_lock_ledgers = 500
        wrapper.initialize(&admin, &token_addr, &500_u32);

        // end_ledger = 100 is within 0 + 500 = 500, should succeed
        wrapper.lock_withdrawal(&admin, &user, &100_u32);

        let locked_until: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::LockedUntil(user.clone()))
            .unwrap_or(0);
        assert_eq!(locked_until, 100);
    }

    #[test]
    fn test_lock_withdrawal_extends_existing_lock() {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let user = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(admin.clone());
        let token_addr = sac.address();

        let wrapper_id = env.register(TokenVotesWrapperContract, ());
        let wrapper = TokenVotesWrapperContractClient::new(&env, &wrapper_id);
        // max_lock_ledgers = 1000
        wrapper.initialize(&admin, &token_addr, &1000_u32);

        // First lock until ledger 100
        wrapper.lock_withdrawal(&admin, &user, &100_u32);

        // Extend to 500 (within bounds: 500 - 0 <= 1000)
        wrapper.lock_withdrawal(&admin, &user, &500_u32);

        let locked_until: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::LockedUntil(user.clone()))
            .unwrap_or(0);
        assert_eq!(locked_until, 500);
    }
}
