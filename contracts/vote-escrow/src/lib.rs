#![no_std]

use soroban_sdk::{contract, contractimpl, contracttype, token, Address, Env, Vec};

mod error;
mod events;

pub use error::VoteEscrowError;
pub use events::*;

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Lock {
    pub owner: Address,
    pub amount: i128,
    pub start_ledger: u32,
    pub end_ledger: u32,
    pub initial_voting_power: i128,
    pub withdrawn: bool,
}

#[contracttype]
pub enum DataKey {
    Admin,
    LockedToken,
    MinLockDuration,
    MaxLockDuration,
    MaxMultiplierBps,
    Lock(Address),
    /// Monotonic count of historical lock records ever appended for this owner.
    /// The number of *retained* records is `min(count, MAX_LOCK_HISTORY_ENTRIES)`.
    LockHistoryCount(Address),
    /// One slot of the per-owner history ring buffer. Slot `n % MAX_LOCK_HISTORY_ENTRIES`
    /// holds the `n`-th appended (withdrawn) lock record.
    LockHistoryEntry(Address, u32),
    TotalLocked,
    /// Cumulative initial voting power of all active locks, for use in
    /// `get_past_total_supply`. This tracks `initial_voting_power` (which includes
    /// the boost multiplier) so that the total-voting-power/supply ratio never
    /// exceeds the configured boost ceiling.
    TotalVotingPower,
    /// Number of global total-supply checkpoints appended so far.
    GlobalCheckpointCount,
    /// Checkpoint `i` is `(ledger, total_locked)`, stored under its own key so
    /// appending one checkpoint never rewrites the earlier history.
    GlobalCheckpoint(u32),
    /// Checkpoint `i` is `(ledger, total_voting_power)`, stored under its own key
    /// so appending one checkpoint never rewrites the earlier history.
    GlobalVotingPowerCheckpoint(u32),
}

/// Maximum number of withdrawn lock records retained per owner.
///
/// `withdraw` appends to a fixed-size ring buffer instead of reading, pushing
/// and rewriting an unbounded `Vec<Lock>`, so storage per owner and work per
/// withdrawal are both bounded. Older records are evicted once the buffer is
/// full; `LockHistoryCount` still tracks the monotonic append position.
pub const MAX_LOCK_HISTORY_ENTRIES: u32 = 32;

/// Hard upper bound on `max_multiplier_bps` accepted by `update_escrow_config`
/// and `initialize`. A 20x multiplier (200 000 bps) is generous enough for any
/// real governance deployment while keeping downstream boost arithmetic safely
/// inside `i128` for any plausible lock amount.
pub const MAX_MULTIPLIER_BPS_CEILING: u32 = 200_000;
pub const INSTANCE_TTL_THRESHOLD: u32 = 100_000;
pub const INSTANCE_EXTEND_TTL: u32 = 300_000;

/// TTL, in ledgers, that persistent entries (locks, lock history and global
/// checkpoints) are extended to whenever they are written or read: about one
/// year at 5-second ledgers, the same window the other NebGov contracts use.
/// Locks run for up to `max_lock_duration`, so an entry must outlive a lock
/// nobody touches for weeks or months; the previous 100_000 (~6 days) let an
/// idle lock be archived long before it matured.
pub const PERSISTENT_TTL_LEDGERS: u32 = 6_307_200;

pub(crate) fn extend_instance_ttl(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(INSTANCE_TTL_THRESHOLD, INSTANCE_EXTEND_TTL);
}

#[contract]
pub struct VoteEscrowContract;

#[contractimpl]
impl VoteEscrowContract {
    pub fn initialize(
        env: Env,
        admin: Address,
        locked_token: Address,
        min_lock_duration: u32,
        max_lock_duration: u32,
        max_multiplier_bps: u32,
    ) {
        extend_instance_ttl(&env);
        admin.require_auth();

        if env.storage().instance().has(&DataKey::Admin) {
            env.panic_with_error(VoteEscrowError::AlreadyInitialized);
        }
        Self::validate_escrow_config(
            &env,
            min_lock_duration,
            max_lock_duration,
            max_multiplier_bps,
        );

        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&DataKey::LockedToken, &locked_token);
        env.storage()
            .instance()
            .set(&DataKey::MinLockDuration, &min_lock_duration);
        env.storage()
            .instance()
            .set(&DataKey::MaxLockDuration, &max_lock_duration);
        env.storage()
            .instance()
            .set(&DataKey::MaxMultiplierBps, &max_multiplier_bps);
        env.storage()
            .instance()
            .set(&DataKey::TotalLocked, &0i128);
        env.storage()
            .instance()
            .set(&DataKey::TotalVotingPower, &0i128);

        env.storage()
            .instance()
            .set(&DataKey::GlobalCheckpointCount, &0u32);
    }

    pub fn create_lock(env: Env, owner: Address, amount: i128, duration_ledgers: u32) -> Lock {
        extend_instance_ttl(&env);
        owner.require_auth();

        let min_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let max_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        if duration_ledgers < min_duration || duration_ledgers > max_duration {
            env.panic_with_error(VoteEscrowError::InvalidDuration);
        }

        if amount <= 0 {
            env.panic_with_error(VoteEscrowError::InvalidAmount);
        }

        if env
            .storage()
            .persistent()
            .has(&DataKey::Lock(owner.clone()))
        {
            let existing_lock: Lock = env
                .storage()
                .persistent()
                .get(&DataKey::Lock(owner.clone()))
                .unwrap();
            if !existing_lock.withdrawn {
                env.panic_with_error(VoteEscrowError::LockAlreadyExists);
            }
        }

        let locked_token: Address = env
            .storage()
            .instance()
            .get(&DataKey::LockedToken)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        let current_ledger = env.ledger().sequence();
        let end_ledger = current_ledger.checked_add(duration_ledgers)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));

        let max_multiplier_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        let initial_voting_power =
            Self::compute_initial_voting_power(&env, amount, duration_ledgers, min_duration, max_duration, max_multiplier_bps);

        let lock = Lock {
            owner: owner.clone(),
            amount,
            start_ledger: current_ledger,
            end_ledger,
            initial_voting_power,
            withdrawn: false,
        };

        env.storage()
            .persistent()
            .set(&DataKey::Lock(owner.clone()), &lock);
        Self::refresh_persistent_ttl(&env, &DataKey::Lock(owner.clone()));

        token::Client::new(&env, &locked_token).transfer(&owner, &env.current_contract_address(), &amount);

        let current_total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        let new_total = current_total.checked_add(amount)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalLocked, &new_total);

        let current_vp: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalVotingPower)
            .unwrap_or(0);
        let new_vp = current_vp
            .checked_add(initial_voting_power)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalVotingPower, &new_vp);

        Self::update_global_checkpoint(&env, current_ledger);

        emit_lock_created(&env, &owner, amount, end_ledger, initial_voting_power);

        lock
    }

    pub fn increase_lock_amount(env: Env, owner: Address, additional_amount: i128) -> Lock {
        extend_instance_ttl(&env);
        owner.require_auth();

        if additional_amount <= 0 {
            env.panic_with_error(VoteEscrowError::InvalidAmount);
        }

        let mut lock: Lock = env
            .storage()
            .persistent()
            .get(&DataKey::Lock(owner.clone()))
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::LockNotFound));

        if lock.withdrawn {
            env.panic_with_error(VoteEscrowError::LockAlreadyWithdrawn);
        }

        let locked_token: Address = env
            .storage()
            .instance()
            .get(&DataKey::LockedToken)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        token::Client::new(&env, &locked_token).transfer(&owner, &env.current_contract_address(), &additional_amount);

        let new_amount = lock.amount.checked_add(additional_amount)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));

        let min_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let max_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let max_multiplier_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        let current_ledger = env.ledger().sequence();
        let total_duration = lock.end_ledger.saturating_sub(lock.start_ledger) as i128;
        let remaining_duration = lock.end_ledger.saturating_sub(current_ledger);

        // The existing balance keeps the boost it was granted. `compute_decayed_power`
        // spreads that boost over the whole lock, so it continues to decay unchanged.
        let existing_boost = lock.initial_voting_power.saturating_sub(lock.amount);

        // The top-up is priced as a fresh lock for the time that remains, so a late
        // top-up earns only the boost that remaining time buys. Scaling that boost by
        // `total_duration / remaining_duration` makes the added boost decay to zero
        // at `end_ledger` together with the rest of the balance.
        let added_boost = if remaining_duration == 0 {
            0
        } else {
            let fresh_power = Self::compute_initial_voting_power(
                &env,
                additional_amount,
                remaining_duration,
                min_duration,
                max_duration,
                max_multiplier_bps,
            );
            fresh_power
                .saturating_sub(additional_amount)
                .checked_mul(total_duration)
                .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
                .checked_div(remaining_duration as i128)
                .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
        };

        let old_vp = lock.initial_voting_power;
        let new_initial_voting_power = new_amount
            .checked_add(existing_boost)
            .and_then(|power| power.checked_add(added_boost))
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));

        lock.amount = new_amount;
        lock.initial_voting_power = new_initial_voting_power;

        // Update total voting power: remove old, add new
        let current_vp: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalVotingPower)
            .unwrap_or(0);
        let vp_delta = new_initial_voting_power
            .checked_sub(old_vp)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        let new_vp = current_vp
            .checked_add(vp_delta)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalVotingPower, &new_vp);

        env.storage()
            .persistent()
            .set(&DataKey::Lock(owner.clone()), &lock);
        Self::refresh_persistent_ttl(&env, &DataKey::Lock(owner.clone()));

        let current_total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        let new_total = current_total.checked_add(additional_amount)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalLocked, &new_total);

        Self::update_global_checkpoint(&env, current_ledger);

        emit_lock_increased(&env, &owner, additional_amount, lock.initial_voting_power);

        lock
    }

    pub fn extend_lock(env: Env, owner: Address, new_end_ledger: u32) -> Lock {
        extend_instance_ttl(&env);
        owner.require_auth();

        let mut lock: Lock = env
            .storage()
            .persistent()
            .get(&DataKey::Lock(owner.clone()))
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::LockNotFound));

        if lock.withdrawn {
            env.panic_with_error(VoteEscrowError::LockAlreadyWithdrawn);
        }

        if new_end_ledger <= lock.end_ledger {
            env.panic_with_error(VoteEscrowError::InvalidEndLedger);
        }

        let min_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let max_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let max_multiplier_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        let new_duration = new_end_ledger.saturating_sub(lock.start_ledger);

        if new_duration < min_duration || new_duration > max_duration {
            env.panic_with_error(VoteEscrowError::InvalidDuration);
        }

        let old_vp = lock.initial_voting_power;
        let old_end_ledger = lock.end_ledger;
        let new_initial_voting_power =
            Self::compute_initial_voting_power(&env, lock.amount, new_duration, min_duration, max_duration, max_multiplier_bps);

        lock.end_ledger = new_end_ledger;
        lock.initial_voting_power = new_initial_voting_power;

        // Update total voting power: remove old, add new
        let current_vp: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalVotingPower)
            .unwrap_or(0);
        let vp_delta = new_initial_voting_power
            .checked_sub(old_vp)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        let new_vp = current_vp
            .checked_add(vp_delta)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalVotingPower, &new_vp);

        env.storage()
            .persistent()
            .set(&DataKey::Lock(owner.clone()), &lock);
        Self::refresh_persistent_ttl(&env, &DataKey::Lock(owner.clone()));

        let current_ledger = env.ledger().sequence();
        Self::update_global_checkpoint(&env, current_ledger);

        emit_lock_extended(&env, &owner, old_end_ledger, new_end_ledger);

        lock
    }

    pub fn withdraw(env: Env, owner: Address) -> i128 {
        extend_instance_ttl(&env);
        owner.require_auth();

        let mut lock: Lock = env
            .storage()
            .persistent()
            .get(&DataKey::Lock(owner.clone()))
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::LockNotFound));

        if lock.withdrawn {
            env.panic_with_error(VoteEscrowError::LockAlreadyWithdrawn);
        }

        let current_ledger = env.ledger().sequence();

        if current_ledger < lock.end_ledger {
            env.panic_with_error(VoteEscrowError::LockNotMatured);
        }

        let locked_token: Address = env
            .storage()
            .instance()
            .get(&DataKey::LockedToken)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        token::Client::new(&env, &locked_token).transfer(
            &env.current_contract_address(),
            &owner,
            &lock.amount,
        );

        // Remove this lock's initial voting power from the total
        let current_vp: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalVotingPower)
            .unwrap_or(0);
        let new_vp = current_vp
            .checked_sub(lock.initial_voting_power)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalVotingPower, &new_vp);

        lock.withdrawn = true;

        Self::append_lock_history(&env, &owner, &lock);

        env.storage()
            .persistent()
            .remove(&DataKey::Lock(owner.clone()));

        let current_total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        let new_total = current_total.checked_sub(lock.amount)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::TotalLocked, &new_total);

        Self::update_global_checkpoint(&env, current_ledger);

        emit_lock_withdrawn(&env, &owner, lock.amount);

        lock.amount
    }

    pub fn get_votes(env: Env, account: Address) -> i128 {
        extend_instance_ttl(&env);
        let key = DataKey::Lock(account);
        let lock_opt: Option<Lock> = env.storage().persistent().get(&key);

        match lock_opt {
            Some(lock) => {
                // Reading a lock extends it, so a lock that is still being
                // voted with is not archived before it can be withdrawn.
                Self::refresh_persistent_ttl(&env, &key);
                if lock.withdrawn {
                    return 0;
                }
                let current_ledger = env.ledger().sequence();
                Self::compute_decayed_power(&env, &lock, current_ledger)
            }
            None => 0,
        }
    }

    pub fn get_past_votes(env: Env, account: Address, ledger: u32) -> i128 {
        extend_instance_ttl(&env);

        // Reject ledgers that are in the future relative to the current block.
        let current_ledger = env.ledger().sequence();
        if ledger > current_ledger {
            env.panic_with_error(VoteEscrowError::FutureLedger);
        }

        let lock_opt: Option<Lock> = env
            .storage()
            .persistent()
            .get(&DataKey::Lock(account.clone()));

        // A live lock's voting power is determined by compute_decayed_power, which
        // correctly handles all ledger positions:
        //   - ledger >= end_ledger → lock.amount (matured lock rule)
        //   - ledger < start_ledger → 0
        //   - start_ledger <= ledger < end_ledger → decayed power
        if let Some(lock) = lock_opt {
            Self::refresh_persistent_ttl(&env, &DataKey::Lock(account.clone()));
            if ledger >= lock.start_ledger && ledger < lock.end_ledger {
                return Self::compute_decayed_power(&env, &lock, ledger);
            }
        }

        // Scan only the bounded history window. The previous implementation
        // walked an unbounded `Vec<Lock>` on every historical query.
        let retained = Self::retained_history_len(&env, &account);
        for index in 0..retained {
            if let Some(historical_lock) = Self::read_lock_history_entry(&env, &account, index) {
                if ledger >= historical_lock.start_ledger && ledger < historical_lock.end_ledger {
                    return Self::compute_decayed_power(&env, &historical_lock, ledger);
                }
            }
        }

        0
    }

    pub fn get_past_total_supply(env: Env, ledger: u32) -> i128 {
        extend_instance_ttl(&env);
        Self::binary_search_voting_power_checkpoint(&env, ledger)
    }

    /// Raw total token amount locked across all accounts at or before `ledger`.
    /// Does not include voting-power boost. Use this for pure supply queries.
    pub fn get_total_locked(env: Env) -> i128 {
        extend_instance_ttl(&env);
        env.storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized))
    }

    pub fn token(env: Env) -> Address {
        extend_instance_ttl(&env);
        env.storage()
            .instance()
            .get(&DataKey::LockedToken)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized))
    }

    pub fn get_total_locked(env: Env) -> i128 {
        extend_instance_ttl(&env);
        env.storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized))
    }

    pub fn get_admin(env: Env) -> Address {
        extend_instance_ttl(&env);
        env.storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized))
    }

    pub fn get_lock(env: Env, owner: Address) -> Option<Lock> {
        extend_instance_ttl(&env);
        let key = DataKey::Lock(owner);
        let lock: Option<Lock> = env.storage().persistent().get(&key);
        if lock.is_some() {
            Self::refresh_persistent_ttl(&env, &key);
        }
        lock
    }

    pub fn get_lock_history(env: Env, owner: Address, offset: u32, limit: u32) -> Vec<Lock> {
        extend_instance_ttl(&env);
        let retained = Self::retained_history_len(&env, &owner);
        let mut result = Vec::new(&env);

        if offset >= retained || limit == 0 {
            return result;
        }

        let end = offset.saturating_add(limit).min(retained);
        for index in offset..end {
            if let Some(entry) = Self::read_lock_history_entry(&env, &owner, index) {
                result.push_back(entry);
            }
        }
        result
    }

    pub fn update_escrow_config(
        env: Env,
        admin: Address,
        min_lock_duration: u32,
        max_lock_duration: u32,
        max_multiplier_bps: u32,
    ) {
        extend_instance_ttl(&env);
        admin.require_auth();

        // Verify the caller is the stored admin, not just any authenticated address.
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        if admin != stored_admin {
            env.panic_with_error(VoteEscrowError::Unauthorized);
        }

        Self::validate_escrow_config(
            &env,
            min_lock_duration,
            max_lock_duration,
            max_multiplier_bps,
        );

        let old_min_lock_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let old_max_lock_duration: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));
        let old_max_multiplier_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::NotInitialized));

        env.storage()
            .instance()
            .set(&DataKey::MinLockDuration, &min_lock_duration);
        env.storage()
            .instance()
            .set(&DataKey::MaxLockDuration, &max_lock_duration);
        env.storage()
            .instance()
            .set(&DataKey::MaxMultiplierBps, &max_multiplier_bps);

        emit_escrow_config_updated(
            &env,
            EscrowConfigUpdatedEvent {
                old_min_lock_duration,
                new_min_lock_duration: min_lock_duration,
                old_max_lock_duration,
                new_max_lock_duration: max_lock_duration,
                old_max_multiplier_bps,
                new_max_multiplier_bps: max_multiplier_bps,
            },
        );
    }

    /// Reject configurations that would permanently brick new locks or corrupt
    /// voting-power arithmetic. Shared by `initialize` and
    /// `update_escrow_config` so a contract can never start, or be moved, into
    /// a state the other path would refuse:
    ///
    /// 1. `max_lock_duration == 0` would make every duration invalid at the
    ///    `duration_ledgers > max_duration` guard in `create_lock`
    ///    (`InvalidDuration`).
    /// 2. `min_lock_duration > max_lock_duration` inverts the valid range so the
    ///    same guard can never pass (`InvalidDuration`).
    /// 3. `max_multiplier_bps` above [`MAX_MULTIPLIER_BPS_CEILING`] risks i128
    ///    overflow in the boost calculation
    ///    `amount * max_multiplier_bps / 10_000` (`InvalidAmount`).
    fn validate_escrow_config(
        env: &Env,
        min_lock_duration: u32,
        max_lock_duration: u32,
        max_multiplier_bps: u32,
    ) {
        if max_lock_duration == 0 {
            env.panic_with_error(VoteEscrowError::InvalidDuration);
        }
        if min_lock_duration > max_lock_duration {
            env.panic_with_error(VoteEscrowError::InvalidDuration);
        }
        if max_multiplier_bps > MAX_MULTIPLIER_BPS_CEILING {
            env.panic_with_error(VoteEscrowError::InvalidAmount);
        }
    }

    fn compute_initial_voting_power(
        env: &Env,
        amount: i128,
        duration_ledgers: u32,
        min_duration: u32,
        max_duration: u32,
        max_multiplier_bps: u32,
    ) -> i128 {
        if duration_ledgers <= min_duration {
            return amount;
        }

        let duration_range = max_duration.saturating_sub(min_duration) as i128;
        if duration_range == 0 {
            let boost = amount
                .checked_mul(max_multiplier_bps as i128)
                .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
                .checked_div(10000)
                .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
            return amount
                .checked_add(boost)
                .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        }

        let applicable_duration = (duration_ledgers.saturating_sub(min_duration)) as i128;
        let applicable_bps = applicable_duration
            .checked_mul(max_multiplier_bps as i128)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
            .checked_div(duration_range)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));

        let boost = amount
            .checked_mul(applicable_bps)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
            .checked_div(10000)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));

        amount
            .checked_add(boost)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
    }

    fn compute_decayed_power(env: &Env, lock: &Lock, current_ledger: u32) -> i128 {
        if current_ledger >= lock.end_ledger {
            return lock.amount;
        }

        if current_ledger < lock.start_ledger {
            return 0;
        }

        let duration = lock.end_ledger.saturating_sub(lock.start_ledger) as i128;
        if duration == 0 {
            return lock.amount;
        }

        let remaining = (lock.end_ledger.saturating_sub(current_ledger)) as i128;

        let boost = lock.initial_voting_power.saturating_sub(lock.amount);
        let decayed_boost = boost
            .checked_mul(remaining)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow))
            .checked_div(duration)
            .unwrap_or(0);

        lock.amount
            .checked_add(decayed_boost)
            .unwrap_or(lock.amount)
    }

    /// Number of history records currently retained for `owner`.
    ///
    /// Capped at [`MAX_LOCK_HISTORY_ENTRIES`] so history reads stay bounded no
    /// matter how many lock/withdraw cycles the owner has performed.
    fn retained_history_len(env: &Env, owner: &Address) -> u32 {
        let key = DataKey::LockHistoryCount(owner.clone());
        let count: Option<u32> = env.storage().persistent().get(&key);
        match count {
            Some(count) => {
                Self::refresh_persistent_ttl(env, &key);
                count.min(MAX_LOCK_HISTORY_ENTRIES)
            }
            None => 0,
        }
    }

    /// Append one withdrawn lock to `owner`'s bounded history ring buffer.
    ///
    /// A constant number of storage writes per withdrawal, regardless of how
    /// long the history is — the previous implementation read the whole
    /// unbounded entry, pushed, and wrote it all back.
    fn append_lock_history(env: &Env, owner: &Address, lock: &Lock) {
        let count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::LockHistoryCount(owner.clone()))
            .unwrap_or(0);
        let slot = count % MAX_LOCK_HISTORY_ENTRIES;
        let entry_key = DataKey::LockHistoryEntry(owner.clone(), slot);
        env.storage().persistent().set(&entry_key, lock);
        Self::refresh_persistent_ttl(env, &entry_key);
        let count_key = DataKey::LockHistoryCount(owner.clone());
        env.storage()
            .persistent()
            .set(&count_key, &count.saturating_add(1));
        Self::refresh_persistent_ttl(env, &count_key);
    }

    /// Read the `index`-th retained history record, oldest first.
    ///
    /// Returns `None` when `index` falls outside the retained window.
    fn read_lock_history_entry(env: &Env, owner: &Address, index: u32) -> Option<Lock> {
        let count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::LockHistoryCount(owner.clone()))
            .unwrap_or(0);
        let retained = count.min(MAX_LOCK_HISTORY_ENTRIES);
        if index >= retained {
            return None;
        }
        // Map the retained logical index through the ring buffer to a slot.
        let logical = count.saturating_sub(retained).saturating_add(index);
        let slot = logical % MAX_LOCK_HISTORY_ENTRIES;
        let key = DataKey::LockHistoryEntry(owner.clone(), slot);
        let entry: Option<Lock> = env.storage().persistent().get(&key);
        if entry.is_some() {
            Self::refresh_persistent_ttl(env, &key);
        }
        entry
    }

    /// Append `(ledger, total_locked)` as the next global checkpoint.
    ///
    /// Each checkpoint has its own persistent key, so appending costs the same
    /// number of storage operations however long the history grows.
    fn update_global_checkpoint(env: &Env, ledger: u32) {
        let total_locked: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);

        let total_voting_power: i128 = env
            .storage()
            .instance()
            .get(&DataKey::TotalVotingPower)
            .unwrap_or(0);

        let index: u32 = env
            .storage()
            .instance()
            .get(&DataKey::GlobalCheckpointCount)
            .unwrap_or(0);

        // Store total_locked checkpoint.
        let key = DataKey::GlobalCheckpoint(index);
        env.storage()
            .persistent()
            .set(&key, &(ledger, total_locked));
        Self::refresh_persistent_ttl(env, &key);

        // Store total_voting_power checkpoint.
        let vp_key = DataKey::GlobalVotingPowerCheckpoint(index);
        env.storage()
            .persistent()
            .set(&vp_key, &(ledger, total_voting_power));
        Self::refresh_persistent_ttl(env, &vp_key);

        let next = index
            .checked_add(1)
            .unwrap_or_else(|| env.panic_with_error(VoteEscrowError::ArithmeticOverflow));
        env.storage()
            .instance()
            .set(&DataKey::GlobalCheckpointCount, &next);
    }

    /// Extend `key` to [`PERSISTENT_TTL_LEDGERS`]. `key` must exist:
    /// extending a missing persistent entry traps.
    fn refresh_persistent_ttl(env: &Env, key: &DataKey) {
        env.storage()
            .persistent()
            .extend_ttl(key, PERSISTENT_TTL_LEDGERS, PERSISTENT_TTL_LEDGERS);
    }

    /// Total locked at the latest checkpoint at or before `ledger`, or `0` when no
    /// checkpoint is that old. Binary search reads O(log n) checkpoint entries.
    fn binary_search_checkpoint(env: &Env, ledger: u32) -> i128 {
        let count: u32 = env
            .storage()
            .instance()
            .get(&DataKey::GlobalCheckpointCount)
            .unwrap_or(0);

        let mut low = 0;
        let mut high = count;

        while low < high {
            let mid = low + (high - low) / 2;
            if Self::read_checkpoint(env, mid).0 <= ledger {
                low = mid + 1;
            } else {
                high = mid;
            }
        }

        if low == 0 {
            0
        } else {
            Self::read_checkpoint(env, low - 1).1
        }
    }

    /// Read checkpoint `index`. Every index below the stored count was written by
    /// `update_global_checkpoint` and is never removed, so the entry must exist.
    fn read_checkpoint(env: &Env, index: u32) -> (u32, i128) {
        env.storage()
            .persistent()
            .get(&DataKey::GlobalCheckpoint(index))
            .expect("global checkpoint below the stored count must exist")
    }

    /// Binary search the global voting-power checkpoints to find the total voting
    /// power at or before `ledger`. Each checkpoint stores `(ledger, total_voting_power)`.
    fn binary_search_voting_power_checkpoint(env: &Env, ledger: u32) -> i128 {
        let count: u32 = env
            .storage()
            .instance()
            .get(&DataKey::GlobalCheckpointCount)
            .unwrap_or(0);

        let mut low = 0;
        let mut high = count;

        while low < high {
            let mid = low + (high - low) / 2;
            if Self::read_voting_power_checkpoint(env, mid).0 <= ledger {
                low = mid + 1;
            } else {
                high = mid;
            }
        }

        if low == 0 {
            0
        } else {
            Self::read_voting_power_checkpoint(env, low - 1).1
        }
    }

    /// Read checkpoint `index` from the global voting-power checkpoints. Every index
    /// below the stored count was written by `update_global_checkpoint` and is never
    /// removed, so the entry must exist.
    fn read_voting_power_checkpoint(env: &Env, index: u32) -> (u32, i128) {
        env.storage()
            .persistent()
            .get(&DataKey::GlobalVotingPowerCheckpoint(index))
            .expect("global voting-power checkpoint below the stored count must exist")
    }
}

#[cfg(test)]
mod tests;
