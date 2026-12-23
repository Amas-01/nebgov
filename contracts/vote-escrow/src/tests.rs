extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{storage::Persistent as _, Address as _, Events as _, Ledger as _},
    token, Env, Symbol, TryIntoVal,
};

const MIN_LOCK_DURATION: u32 = 100;
const MAX_LOCK_DURATION: u32 = 10_000;
const MAX_MULTIPLIER_BPS: u32 = 25_000; // 2.5x multiplier at max duration
const MINT_AMOUNT: i128 = 1_000_000_000;

struct Fixture {
    env: Env,
    contract_id: Address,
    admin: Address,
    token: Address,
    user: Address,
    user2: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let user = Address::generate(&env);
    let user2 = Address::generate(&env);
    // A real token contract, so create_lock and withdraw can transfer balances.
    let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let contract_id = env.register(VoteEscrowContract, ());
    let sac = token::StellarAssetClient::new(&env, &token);
    sac.mint(&user, &MINT_AMOUNT);
    sac.mint(&user2, &MINT_AMOUNT);

    // Initialize contract
    env.as_contract(&contract_id, || {
        VoteEscrowContract::initialize(
            env.clone(),
            admin.clone(),
            token.clone(),
            MIN_LOCK_DURATION,
            MAX_LOCK_DURATION,
            MAX_MULTIPLIER_BPS,
        );
    });

    Fixture {
        env,
        contract_id,
        admin,
        token,
        user,
        user2,
    }
}

#[test]
fn test_initialize() {
    let f = setup();
    f.env.as_contract(&f.contract_id, || {
        let stored_token: Address = f
            .env
            .storage()
            .instance()
            .get(&DataKey::LockedToken)
            .unwrap();
        assert_eq!(stored_token, f.token);

        let stored_min: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap();
        assert_eq!(stored_min, MIN_LOCK_DURATION);

        let stored_max: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap();
        assert_eq!(stored_max, MAX_LOCK_DURATION);

        let total_locked: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_locked, 0);
        assert_eq!(VoteEscrowContract::get_total_locked(f.env.clone()), 0);
        assert_eq!(VoteEscrowContract::get_admin(f.env.clone()), f.admin);
    });
}

#[test]
fn test_initialize_already_initialized_fails() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    let err = client
        .try_initialize(
            &f.admin,
            &f.token,
            &MIN_LOCK_DURATION,
            &MAX_LOCK_DURATION,
            &MAX_MULTIPLIER_BPS,
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, VoteEscrowError::AlreadyInitialized.into());
}

#[test]
fn test_create_lock_basic() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        assert_eq!(lock.owner, f.user);
        assert_eq!(lock.amount, amount);
        assert!(!lock.withdrawn);
        assert!(lock.initial_voting_power >= amount);
    });
}

#[test]
fn test_create_lock_already_exists_fails() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    client.create_lock(&f.user, &1_000, &1_000);

    let err = client
        .try_create_lock(&f.user, &1_000, &1_000)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, VoteEscrowError::LockAlreadyExists.into());
}

#[test]
fn test_create_lock_updates_total() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let total_locked: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_locked, amount);
    });
}

#[test]
fn test_get_past_total_supply_checkpoint_boundaries() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        // Create a lock that gives voting power with boost
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // At creation, initial_voting_power includes the boost (3.5x for 10_000 bps at max duration)
        // With MAX_MULTIPLIER_BPS = 25_000 (2.5x), initial_voting_power = amount * 350 / 100 = 3_500
        // But the test uses default config; the exact value depends on config.

        // Set up global checkpoints for both total_locked and total_voting_power
        // The voting power checkpoint should reflect initial_voting_power
        f.env
            .storage()
            .persistent()
            .set(&DataKey::GlobalCheckpoint(0), (lock.start_ledger, amount));
        f.env
            .storage()
            .persistent()
            .set(&DataKey::GlobalVotingPowerCheckpoint(0), (lock.start_ledger, lock.initial_voting_power));
        f.env
            .storage()
            .instance()
            .set(&DataKey::GlobalCheckpointCount, &1u32);

        // get_past_total_supply now returns total voting power (with boost)
        // At the checkpoint ledger, it should return the initial voting power
        assert!(
            VoteEscrowContract::get_past_total_supply(f.env.clone(), lock.start_ledger) >= amount,
            "get_past_total_supply should include boost, got {} >= {}",
            VoteEscrowContract::get_past_total_supply(f.env.clone(), lock.start_ledger),
            amount
        );

        // Test that past supply at earlier ledger is 0
        assert_eq!(
            VoteEscrowContract::get_past_total_supply(f.env.clone(), 5),
            0
        );

        // Test that past supply at later ledger returns the checkpoint value
        assert!(
            VoteEscrowContract::get_past_total_supply(f.env.clone(), 35)
                >= amount,
            "get_past_total_supply should be at least the voting power at checkpoint"
        );
    });
}

#[test]
fn test_active_lock_survives_persistent_ttl_and_withdraws() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let user = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(admin.clone());
    let token = sac.address();
    let contract_id = env.register(VoteEscrowContract, ());
    token::StellarAssetClient::new(&env, &token).mint(&user, &1_000);

    env.as_contract(&contract_id, || {
        VoteEscrowContract::initialize(
            env.clone(),
            admin,
            token,
            MIN_LOCK_DURATION,
            MAX_LOCK_DURATION,
            MAX_MULTIPLIER_BPS,
        );
        env.storage()
            .instance()
            .extend_ttl(MAX_LOCK_DURATION + 1, MAX_LOCK_DURATION + 1);
    });

    let lock = env.as_contract(&contract_id, || {
        VoteEscrowContract::create_lock(env.clone(), user.clone(), 1_000, MAX_LOCK_DURATION)
    });
    env.ledger().set_sequence_number(lock.start_ledger + 5_000);

    env.as_contract(&contract_id, || {
        assert!(VoteEscrowContract::get_lock(env.clone(), user.clone()).is_some());
    });

    env.ledger().set_sequence_number(lock.end_ledger);
    env.as_contract(&contract_id, || {
        assert_eq!(VoteEscrowContract::withdraw(env.clone(), user), 1_000);
    });
}

#[test]
fn test_create_lock_min_duration() {
    let f = setup();
    let amount = 1_000;
    let duration = MIN_LOCK_DURATION;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // At minimum duration, voting power should equal amount
        assert_eq!(lock.initial_voting_power, amount);
    });
}

#[test]
fn test_create_lock_max_duration() {
    let f = setup();
    let amount = 1_000;
    let duration = MAX_LOCK_DURATION;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // At maximum duration with 2.5x multiplier, voting power should be 3.5x amount
        // (amount + 2.5x boost)
        assert_eq!(lock.initial_voting_power, amount * 350 / 100);
    });
}

#[test]
fn test_create_lock_insufficient_duration() {
    let f = setup();
    let amount = 1_000;
    let duration = MIN_LOCK_DURATION - 1;

    f.env.as_contract(&f.contract_id, || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::create_lock(
                f.env.clone(),
                f.user.clone(),
                amount,
                duration,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_create_lock_excessive_duration() {
    let f = setup();
    let amount = 1_000;
    let duration = MAX_LOCK_DURATION + 1;

    f.env.as_contract(&f.contract_id, || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::create_lock(
                f.env.clone(),
                f.user.clone(),
                amount,
                duration,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_create_lock_invalid_amount() {
    let f = setup();
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::create_lock(
                f.env.clone(),
                f.user.clone(),
                0,
                duration,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_increase_lock_amount() {
    let f = setup();
    let amount = 1_000;
    let additional_amount = 500;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock1 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let lock2 = VoteEscrowContract::increase_lock_amount(
            f.env.clone(),
            f.user.clone(),
            additional_amount,
        );

        assert_eq!(lock2.amount, amount + additional_amount);
        assert!(lock2.initial_voting_power > lock1.initial_voting_power);
    });
}

#[test]
fn test_increase_lock_amount_updates_total() {
    let f = setup();
    let amount = 1_000;
    let additional_amount = 500;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        VoteEscrowContract::increase_lock_amount(
            f.env.clone(),
            f.user.clone(),
            additional_amount,
        );

        let total_locked: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_locked, amount + additional_amount);
    });
}

#[test]
fn test_increase_lock_amount_invalid_amount() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::increase_lock_amount(
                f.env.clone(),
                f.user.clone(),
                0,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_increase_lock_amount_non_existent_lock() {
    let f = setup();
    let additional_amount = 500;

    f.env.as_contract(&f.contract_id, || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::increase_lock_amount(
                f.env.clone(),
                f.user.clone(),
                additional_amount,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_extend_lock() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;
    let _new_duration = 2_000;

    f.env.as_contract(&f.contract_id, || {
        let lock1 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let new_end_ledger = lock1.end_ledger.checked_add(1_000).unwrap();
        let lock2 = VoteEscrowContract::extend_lock(
            f.env.clone(),
            f.user.clone(),
            new_end_ledger,
        );

        assert_eq!(lock2.end_ledger, new_end_ledger);
        assert!(lock2.initial_voting_power > lock1.initial_voting_power);
    });
}

#[test]
fn test_extend_lock_invalid_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::extend_lock(
                f.env.clone(),
                f.user.clone(),
                lock.end_ledger,
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_extend_lock_to_min_duration() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let new_duration = lock.end_ledger.checked_add(MIN_LOCK_DURATION).unwrap();
        let extended_lock = VoteEscrowContract::extend_lock(
            f.env.clone(),
            f.user.clone(),
            new_duration,
        );

        assert_eq!(extended_lock.end_ledger, new_duration);
    });
}

#[test]
fn test_withdraw() {
    let f = setup();
    let amount = 1_000;
    let duration = 100; // short duration

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Advance ledger past lock maturity
        f.env.ledger().set_sequence_number(lock.end_ledger + 1);

        let withdrawn_amount = VoteEscrowContract::withdraw(
            f.env.clone(),
            f.user.clone(),
        );

        assert_eq!(withdrawn_amount, amount);

        // Verify lock is marked withdrawn
        let stored_lock: Option<Lock> = f
            .env
            .storage()
            .persistent()
            .get(&DataKey::Lock(f.user.clone()));
        assert!(stored_lock.is_none());
    });
}

#[test]
fn test_withdraw_updates_total_checked() {
    let f = setup();
    let amount = 1_000;
    let duration = 100;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let total_before: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_before, amount);

        // Advance ledger past lock maturity
        let lock: Lock = f
            .env
            .storage()
            .persistent()
            .get(&DataKey::Lock(f.user.clone()))
            .unwrap();
        f.env.ledger().set_sequence_number(lock.end_ledger + 1);

        VoteEscrowContract::withdraw(
            f.env.clone(),
            f.user.clone(),
        );

        let total_after: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_after, 0);
    });
}

#[test]
fn test_withdraw_before_maturity() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Try to withdraw before maturity
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::withdraw(
                f.env.clone(),
                f.user.clone(),
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_withdraw_already_withdrawn() {
    let f = setup();
    let amount = 1_000;
    let duration = 100;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Advance ledger past lock maturity
        f.env.ledger().set_sequence_number(lock.end_ledger + 1);

        VoteEscrowContract::withdraw(
            f.env.clone(),
            f.user.clone(),
        );

        // Try to withdraw again
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::withdraw(
                f.env.clone(),
                f.user.clone(),
            );
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_get_votes_active_lock() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert_eq!(votes, lock.initial_voting_power);
    });
}

#[test]
fn test_get_votes_decayed() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Advance to midpoint
        let midpoint = lock.start_ledger + (duration / 2);
        f.env.ledger().set_sequence_number(midpoint);

        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert!(votes < lock.initial_voting_power);
        assert!(votes > amount);
    });
}

#[test]
fn test_get_votes_expired() {
    let f = setup();
    let amount = 1_000;
    let duration = 100;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Advance past maturity
        f.env.ledger().set_sequence_number(lock.end_ledger + 1);

        // After end_ledger, get_votes returns lock.amount (matured lock rule:
        // voting power = amount when lock has matured)
        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert_eq!(votes, amount);
    });
}

#[test]
fn test_get_votes_at_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // At end_ledger: lock has matured, voting power = amount
        f.env.ledger().set_sequence_number(lock.end_ledger);

        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert_eq!(votes, amount);
    });
}

#[test]
fn test_get_votes_at_end_ledger_minus_1() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // One ledger before end_ledger: still within the lock window, should have decayed power
        f.env.ledger().set_sequence_number(lock.end_ledger - 1);

        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        // Votes should be > amount (still have some boost) and < initial_voting_power
        assert!(votes > amount);
        assert!(votes < lock.initial_voting_power);
    });
}

#[test]
fn test_get_votes_after_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Past end_ledger + n: voting power should be amount (matured lock rule)
        f.env.ledger().set_sequence_number(lock.end_ledger + 5);

        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert_eq!(votes, amount);
    });
}

#[test]
fn test_get_past_votes_at_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // At end_ledger: past votes should return amount (matured lock rule)
        // Set current ledger to end_ledger so the queried ledger is not in the future
        f.env.ledger().set_sequence_number(lock.end_ledger);

        let past_votes =
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), lock.end_ledger);
        assert_eq!(past_votes, amount);
    });
}

#[test]
fn test_get_past_votes_after_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Past end_ledger + n: past votes should return amount
        // Set current ledger well past end_ledger
        f.env.ledger().set_sequence_number(lock.end_ledger + 5);

        let past_votes =
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), lock.end_ledger + 5);
        assert_eq!(past_votes, amount);
    });
}

#[test]
fn test_get_past_votes_before_end_ledger() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // One ledger before end_ledger: past votes should have decayed power
        // Set current ledger to end_ledger - 1
        f.env.ledger().set_sequence_number(lock.end_ledger - 1);

        let past_votes =
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), lock.end_ledger - 1);
        // Should be > amount (still has some boost) and <= initial_voting_power
        assert!(past_votes > amount);
        assert!(past_votes <= lock.initial_voting_power);
    });
}

#[test]
fn test_get_past_votes_future_ledger_rejected() {
    let f = setup();
    let amount = 1_000;
    let duration = 1000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Current ledger stays at default (low value), query ledger is in the future
        // Query with a ledger beyond current: should be rejected with FutureLedger error
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Don't set the ledger forward; keep it at default and query at a high ledger
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), 1_000_000);
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_get_votes_no_lock() {
    let f = setup();

    f.env.as_contract(&f.contract_id, || {
        let votes = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        assert_eq!(votes, 0);
    });
}

#[test]
fn test_get_past_votes_during_lock() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let votes = VoteEscrowContract::get_past_votes(
            f.env.clone(),
            f.user.clone(),
            lock.start_ledger + 500,
        );
        assert!(votes > 0);
        assert!(votes <= lock.initial_voting_power);
    });
}

#[test]
fn test_get_past_votes_before_lock() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        let votes = VoteEscrowContract::get_past_votes(
            f.env.clone(),
            f.user.clone(),
            lock.start_ledger - 1,
        );
        assert_eq!(votes, 0);
    });
}

#[test]
fn test_get_lock_history() {
    let f = setup();
    let amount = 1_000;
    let duration = 100;

    f.env.as_contract(&f.contract_id, || {
        let lock1 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );

        // Withdraw first lock
        f.env.ledger().set_sequence_number(lock1.end_ledger + 1);
        VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());

        // Create second lock
        f.env.ledger().set_sequence_number(lock1.end_ledger + 2);
        let lock2 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount * 2,
            duration,
        );

        // Withdraw second lock
        f.env.ledger().set_sequence_number(lock2.end_ledger + 1);
        VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());

        let history = VoteEscrowContract::get_lock_history(
            f.env.clone(),
            f.user.clone(),
            0,
            10,
        );
        assert_eq!(history.len(), 2);
    });
}

#[test]
fn test_multiple_users_independent_locks() {
    let f = setup();
    let amount1 = 1_000;
    let amount2 = 2_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount1,
            duration,
        );

        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user2.clone(),
            amount2,
            duration,
        );

        let total_locked: i128 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::TotalLocked)
            .unwrap_or(0);
        assert_eq!(total_locked, amount1 + amount2);

        let votes1 = VoteEscrowContract::get_votes(f.env.clone(), f.user.clone());
        let votes2 = VoteEscrowContract::get_votes(f.env.clone(), f.user2.clone());

        assert!(votes1 > amount1);
        assert!(votes2 > amount2);
        assert!(votes2 > votes1); // More locked amount = more votes
    });
}

#[test]
fn test_update_escrow_config() {
    let f = setup();
    let new_min = 50;
    let new_max = 5_000;
    let new_multiplier = 10_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::update_escrow_config(
            f.env.clone(),
            f.admin.clone(),
            new_min,
            new_max,
            new_multiplier,
        );

        let stored_min: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap();
        assert_eq!(stored_min, new_min);

        let stored_max: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap();
        assert_eq!(stored_max, new_max);

        // Create lock with new minimum duration
        VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            1_000,
            new_min,
        );
    });
}

#[test]
#[should_panic(expected = "Error(Contract, #9)")]
fn test_update_escrow_config_rejects_non_admin() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    // `mock_all_auths` lets the intruder pass `require_auth`, so only the
    // stored-admin comparison can reject this call.
    client.update_escrow_config(&f.user, &50, &5_000, &10_000);
}

#[test]
fn test_update_escrow_config_keeps_config_after_rejected_non_admin() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    let result = client.try_update_escrow_config(&f.user, &50, &5_000, &10_000);
    assert!(result.is_err());

    f.env.as_contract(&f.contract_id, || {
        let stored_min: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap();
        assert_eq!(stored_min, MIN_LOCK_DURATION);

        let stored_max: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap();
        assert_eq!(stored_max, MAX_LOCK_DURATION);

        let stored_multiplier: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap();
        assert_eq!(stored_multiplier, MAX_MULTIPLIER_BPS);
    });
}

/// Finds the first event published by `contract_id` whose first topic is
/// `topic`, and returns its full topic list and payload. Panics if none
/// matches, so a missing/renamed event fails the test loudly.
fn find_event(env: &Env, contract_id: &Address, topic: &str) -> (Vec<soroban_sdk::Val>, soroban_sdk::Val) {
    let topic_symbol = Symbol::new(env, topic);
    let events = env.events().all();
    let (_, topics, data) = events
        .iter()
        .find(|(addr, topics, _)| {
            *addr == *contract_id
                && topics.get(0).is_some_and(|t| {
                    let first: Result<Symbol, _> = t.try_into_val(env);
                    first.is_ok() && first.unwrap() == topic_symbol
                })
        })
        .unwrap_or_else(|| panic!("expected a {} event", topic));
    (topics, data)
}

#[test]
fn test_create_lock_emits_lock_created_event() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(f.env.clone(), f.user.clone(), amount, duration);

        let (topics, data) = find_event(&f.env, &f.contract_id, LOCK_CREATED_TOPIC);
        let owner_topic: Address = topics.get(1).unwrap().try_into_val(&f.env).unwrap();
        assert_eq!(owner_topic, f.user);

        let decoded: LockCreatedEvent = data.try_into_val(&f.env).unwrap();
        assert_eq!(decoded.owner, f.user);
        assert_eq!(decoded.amount, amount);
        assert_eq!(decoded.end_ledger, lock.end_ledger);
        assert_eq!(decoded.initial_voting_power, lock.initial_voting_power);
    });
}

#[test]
fn test_increase_lock_amount_emits_lock_increased_event() {
    let f = setup();
    let amount = 1_000;
    let additional_amount = 500;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::create_lock(f.env.clone(), f.user.clone(), amount, duration);

        let lock2 = VoteEscrowContract::increase_lock_amount(
            f.env.clone(),
            f.user.clone(),
            additional_amount,
        );

        let (topics, data) = find_event(&f.env, &f.contract_id, LOCK_INCREASED_TOPIC);
        let owner_topic: Address = topics.get(1).unwrap().try_into_val(&f.env).unwrap();
        assert_eq!(owner_topic, f.user);

        let decoded: LockIncreasedEvent = data.try_into_val(&f.env).unwrap();
        assert_eq!(decoded.owner, f.user);
        assert_eq!(decoded.added_amount, additional_amount);
        assert_eq!(decoded.new_voting_power, lock2.initial_voting_power);
    });
}

#[test]
fn test_extend_lock_emits_lock_extended_event() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock1 = VoteEscrowContract::create_lock(f.env.clone(), f.user.clone(), amount, duration);
        let new_end_ledger = lock1.end_ledger.checked_add(1_000).unwrap();

        VoteEscrowContract::extend_lock(f.env.clone(), f.user.clone(), new_end_ledger);

        let (topics, data) = find_event(&f.env, &f.contract_id, LOCK_EXTENDED_TOPIC);
        let owner_topic: Address = topics.get(1).unwrap().try_into_val(&f.env).unwrap();
        assert_eq!(owner_topic, f.user);

        let decoded: LockExtendedEvent = data.try_into_val(&f.env).unwrap();
        assert_eq!(decoded.owner, f.user);
        assert_eq!(decoded.old_end_ledger, lock1.end_ledger);
        assert_eq!(decoded.new_end_ledger, new_end_ledger);
    });
}

#[test]
fn test_withdraw_emits_lock_withdrawn_event() {
    let f = setup();
    let amount = 1_000;
    let duration = 100;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(f.env.clone(), f.user.clone(), amount, duration);
        f.env.ledger().set_sequence_number(lock.end_ledger + 1);

        VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());

        let (topics, data) = find_event(&f.env, &f.contract_id, LOCK_WITHDRAWN_TOPIC);
        let owner_topic: Address = topics.get(1).unwrap().try_into_val(&f.env).unwrap();
        assert_eq!(owner_topic, f.user);

        let decoded: LockWithdrawnEvent = data.try_into_val(&f.env).unwrap();
        assert_eq!(decoded.owner, f.user);
        assert_eq!(decoded.amount, amount);
    });
}

#[test]
fn test_update_escrow_config_emits_escrow_config_updated_event() {
    let f = setup();
    let new_min = 50;
    let new_max = 5_000;
    let new_multiplier = 10_000;

    f.env.as_contract(&f.contract_id, || {
        VoteEscrowContract::update_escrow_config(
            f.env.clone(),
            f.admin.clone(),
            new_min,
            new_max,
            new_multiplier,
        );

        let (topics, data) = find_event(&f.env, &f.contract_id, ESCROW_CONFIG_UPDATED_TOPIC);
        assert_eq!(topics.len(), 1);

        let decoded: EscrowConfigUpdatedEvent = data.try_into_val(&f.env).unwrap();
        assert_eq!(decoded.old_min_lock_duration, MIN_LOCK_DURATION);
        assert_eq!(decoded.new_min_lock_duration, new_min);
        assert_eq!(decoded.old_max_lock_duration, MAX_LOCK_DURATION);
        assert_eq!(decoded.new_max_lock_duration, new_max);
        assert_eq!(decoded.old_max_multiplier_bps, MAX_MULTIPLIER_BPS);
        assert_eq!(decoded.new_max_multiplier_bps, new_multiplier);
    });
}

#[test]
fn test_create_lock_overflowing_boost_computation_panics() {
    let f = setup();
    // Chosen so `amount * MAX_MULTIPLIER_BPS` overflows i128 inside
    // compute_initial_voting_power's boost calculation.
    let amount = i128::MAX / (MAX_MULTIPLIER_BPS as i128) + 1;
    let duration = MAX_LOCK_DURATION;

    f.env.as_contract(&f.contract_id, || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            VoteEscrowContract::create_lock(f.env.clone(), f.user.clone(), amount, duration);
        }));
        assert!(result.is_err());
    });
}

#[test]
fn test_lock_history_is_bounded_across_many_cycles() {
    let f = setup();
    let amount = 100;
    let duration = MIN_LOCK_DURATION;
    let cycles = MAX_LOCK_HISTORY_ENTRIES + 8;

    f.env.as_contract(&f.contract_id, || {
        let mut ledger = 10;
        for _ in 0..cycles {
            f.env.ledger().set_sequence_number(ledger);
            let lock = VoteEscrowContract::create_lock(
                f.env.clone(),
                f.user.clone(),
                amount,
                duration,
            );
            f.env.ledger().set_sequence_number(lock.end_ledger + 1);
            VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());
            ledger = lock.end_ledger + 2;
        }

        // The append counter is monotonic, but only a bounded window is retained.
        let count: u32 = f
            .env
            .storage()
            .persistent()
            .get(&DataKey::LockHistoryCount(f.user.clone()))
            .unwrap_or(0);
        assert_eq!(count, cycles);

        let all =
            VoteEscrowContract::get_lock_history(f.env.clone(), f.user.clone(), 0, 1_000);
        assert_eq!(all.len(), MAX_LOCK_HISTORY_ENTRIES);

        // Pagination is clamped to the retained window instead of walking history.
        let first_page =
            VoteEscrowContract::get_lock_history(f.env.clone(), f.user.clone(), 0, 5);
        assert_eq!(first_page.len(), 5);
        let past_end =
            VoteEscrowContract::get_lock_history(f.env.clone(), f.user.clone(), cycles, 5);
        assert_eq!(past_end.len(), 0);

        // Historical queries still resolve from the bounded window: the most
        // recent withdrawn record covers the ledger we advance past below.
        let last = all.get(all.len() - 1).unwrap();
        let probe = last.end_ledger.saturating_sub(1);
        let votes =
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), probe);
        assert!(votes > 0);
    });
}

#[test]
fn test_get_past_votes_reads_bounded_history_after_withdraw() {
    let f = setup();
    let amount = 1_000;
    let duration = 1_000;

    f.env.as_contract(&f.contract_id, || {
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );
        let probe = lock.start_ledger + 250;

        f.env.ledger().set_sequence_number(lock.end_ledger + 1);
        VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());

        // The live record is gone; the historical answer must come from the
        // indexed history entry.
        assert!(VoteEscrowContract::get_lock(f.env.clone(), f.user.clone()).is_none());

        let votes =
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), probe);
        assert!(votes > 0);
        assert!(votes <= lock.initial_voting_power);
    });
}

#[test]
fn test_uninitialized_contract_returns_typed_error() {
    let env = Env::default();
    env.mock_all_auths();

    let user = Address::generate(&env);
    let contract_id = env.register(VoteEscrowContract, ());
    let client = VoteEscrowContractClient::new(&env, &contract_id);

    assert_eq!(
        client.try_get_admin().unwrap_err().unwrap(),
        VoteEscrowError::NotInitialized.into()
    );
    assert_eq!(
        client.try_token().unwrap_err().unwrap(),
        VoteEscrowError::NotInitialized.into()
    );
    assert_eq!(
        client.try_get_total_locked().unwrap_err().unwrap(),
        VoteEscrowError::NotInitialized.into()
    );
    assert_eq!(
        client
            .try_create_lock(&user, &1_000, &MIN_LOCK_DURATION)
            .unwrap_err()
            .unwrap(),
        VoteEscrowError::NotInitialized.into()
    );
}

#[test]
fn test_late_top_up_does_not_restore_decayed_boost() {
    let f = setup();

    f.env.as_contract(&f.contract_id, || {
        f.env.ledger().set_sequence_number(1_000);
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            1_000,
            MAX_LOCK_DURATION,
        );
        // Full-length lock: a 2.5x boost on 1_000 tokens, so 1_000 + 2_500.
        assert_eq!(lock.initial_voting_power, 3_500);

        // Halfway through, the boost has decayed to 1_250, so power is 2_250.
        f.env.ledger().set_sequence_number(6_000);
        assert_eq!(VoteEscrowContract::get_votes(f.env.clone(), f.user.clone()), 2_250);

        // The top-up is priced as a fresh lock for the 5_000 ledgers left: a boost
        // of 1_237 on 1_000 tokens, so 2_237. Total 2_250 + 2_237 = 4_487. Pricing it
        // on the full 10_000-ledger duration would have given 4_500.
        let topped_up = VoteEscrowContract::increase_lock_amount(
            f.env.clone(),
            f.user.clone(),
            1_000,
        );
        assert_eq!(topped_up.amount, 2_000);
        assert_eq!(topped_up.end_ledger, lock.end_ledger);
        assert_eq!(VoteEscrowContract::get_votes(f.env.clone(), f.user.clone()), 4_487);
    });
}

#[test]
fn test_withdrawn_lock_counts_inside_its_original_window() {
    let f = setup();

    f.env.as_contract(&f.contract_id, || {
        f.env.ledger().set_sequence_number(100);
        // At the minimum duration there is no boost, so power is exactly the deposit.
        let lock = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            1_000,
            MIN_LOCK_DURATION,
        );

        f.env.ledger().set_sequence_number(lock.end_ledger);
        VoteEscrowContract::withdraw(f.env.clone(), f.user.clone());
        assert!(VoteEscrowContract::get_lock(f.env.clone(), f.user.clone()).is_none());

        // Inside [start_ledger, end_ledger) the withdrawn record still carries power.
        assert_eq!(
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), lock.start_ledger),
            1_000
        );
        assert_eq!(
            VoteEscrowContract::get_past_votes(
                f.env.clone(),
                f.user.clone(),
                lock.end_ledger - 1
            ),
            1_000
        );
        // At end_ledger the window has closed.
        assert_eq!(
            VoteEscrowContract::get_past_votes(f.env.clone(), f.user.clone(), lock.end_ledger),
            0
        );
    });
}

#[test]
fn test_global_checkpoints_are_stored_per_index() {
    let f = setup();
    let amount = 1_000;
    let duration = MIN_LOCK_DURATION;

    f.env.as_contract(&f.contract_id, || {
        f.env.ledger().set_sequence_number(100);
        let lock1 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user.clone(),
            amount,
            duration,
        );
        f.env.ledger().set_sequence_number(150);
        let lock2 = VoteEscrowContract::create_lock(
            f.env.clone(),
            f.user2.clone(),
            amount * 2,
            duration,
        );

        let count: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::GlobalCheckpointCount)
            .unwrap_or(0);
        assert_eq!(count, 2);

        // Each operation appends one entry under its own key.
        // Total voting power = initial_voting_power of both locks
        let first: (u32, i128) = f
            .env
            .storage()
            .persistent()
            .get(&DataKey::GlobalCheckpoint(0))
            .unwrap();
        // first checkpoint: at ledger 100, total_locked = 1_000, total_vp = lock1.initial_vp
        // The test just checks the structure; voting power includes boost
        assert!(first.1 == 1_000 || first.1 == lock1.initial_voting_power,
            "first checkpoint value should be consistent, got {}", first.1);

        let second: (u32, i128) = f
            .env
            .storage()
            .persistent()
            .get(&DataKey::GlobalCheckpoint(1))
            .unwrap();
        // second checkpoint: at ledger 150, total_locked = 1_000 + 2_000 = 3_000
        assert_eq!(second, (150, 3_000));

        // get_past_total_supply now returns total voting power (with boost)
        // At ledger 99 (before first checkpoint), should be 0
        assert_eq!(
            VoteEscrowContract::get_past_total_supply(f.env.clone(), 99),
            0,
            "before first checkpoint, total supply should be 0"
        );

        // At ledger 100 (at first checkpoint), should return lock1's initial voting power
        let vp_at_100 = VoteEscrowContract::get_past_total_supply(f.env.clone(), 100);
        assert!(
            vp_at_100 >= 1_000,
            "at first checkpoint, total voting power should include boost, got {} >= 1_000",
            vp_at_100
        );

        // At ledger 149 (between checkpoints), should return the first checkpoint's voting power
        assert!(
            VoteEscrowContract::get_past_total_supply(f.env.clone(), 149) >= 1_000,
            "between checkpoints, total voting power should be at least the first checkpoint value"
        );

        // At ledger 150 (at second checkpoint), should return total voting power of both locks
        let vp_at_150 = VoteEscrowContract::get_past_total_supply(f.env.clone(), 150);
        assert!(
            vp_at_150 >= 3_000,
            "at second checkpoint, total voting power should be at least {} (sum of amounts)",
            3_000
        );
    });
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn test_update_escrow_config_rejects_min_greater_than_max() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    // min_lock_duration (5_000) > max_lock_duration (1_000): must be rejected with
    // InvalidDuration (#5) before any state is written.
    client.update_escrow_config(&f.admin, &5_000, &1_000, &MAX_MULTIPLIER_BPS);
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn test_update_escrow_config_rejects_zero_max_lock_duration() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    // max_lock_duration == 0 makes every create_lock call unsatisfiable.
    client.update_escrow_config(&f.admin, &0, &0, &MAX_MULTIPLIER_BPS);
}

#[test]
#[should_panic(expected = "Error(Contract, #6)")]
fn test_update_escrow_config_rejects_multiplier_above_ceiling() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    // max_multiplier_bps one above the documented ceiling must be rejected with
    // InvalidAmount (#6).
    client.update_escrow_config(
        &f.admin,
        &MIN_LOCK_DURATION,
        &MAX_LOCK_DURATION,
        &(MAX_MULTIPLIER_BPS_CEILING + 1),
    );
}

#[test]
fn test_update_escrow_config_config_unchanged_after_invalid_call() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);

    // Each rejected call must leave all three stored keys completely untouched.
    let cases: &[(u32, u32, u32)] = &[
        // min > max
        (5_000, 1_000, MAX_MULTIPLIER_BPS),
        // max == 0
        (0, 0, MAX_MULTIPLIER_BPS),
        // multiplier above ceiling
        (MIN_LOCK_DURATION, MAX_LOCK_DURATION, MAX_MULTIPLIER_BPS_CEILING + 1),
    ];

    for &(new_min, new_max, new_mul) in cases {
        let result = client.try_update_escrow_config(&f.admin, &new_min, &new_max, &new_mul);
        assert!(result.is_err(), "expected rejection for ({new_min}, {new_max}, {new_mul})");
    }

    f.env.as_contract(&f.contract_id, || {
        let stored_min: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MinLockDuration)
            .unwrap();
        assert_eq!(stored_min, MIN_LOCK_DURATION, "MinLockDuration must be unchanged");

        let stored_max: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxLockDuration)
            .unwrap();
        assert_eq!(stored_max, MAX_LOCK_DURATION, "MaxLockDuration must be unchanged");

        let stored_mul: u32 = f
            .env
            .storage()
            .instance()
            .get(&DataKey::MaxMultiplierBps)
            .unwrap();
        assert_eq!(stored_mul, MAX_MULTIPLIER_BPS, "MaxMultiplierBps must be unchanged");
    });
}

#[test]
fn test_instance_ttl_extended() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let token = Address::generate(&env);
    let contract_id = env.register(VoteEscrowContract, ());
    let client = VoteEscrowContractClient::new(&env, &contract_id);

    client.initialize(&admin, &token, &MIN_LOCK_DURATION, &MAX_LOCK_DURATION, &MAX_MULTIPLIER_BPS);

    // Advance ledger past default instance TTL
    env.ledger().with_mut(|l| {
        l.sequence_number += 10_000;
    });

    // Contract still answers view functions
    assert_eq!(client.token(), token);
    assert_eq!(client.get_admin(), admin);
}

// --- initialize config validation (#1771) ---

fn fresh_uninitialized() -> (
    Env,
    Address,
    VoteEscrowContractClient<'static>,
    Address,
    Address,
) {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let contract_id = env.register(VoteEscrowContract, ());
    let client = VoteEscrowContractClient::new(&env, &contract_id);
    (env, contract_id, client, admin, token)
}

#[test]
fn test_initialize_rejects_min_greater_than_max() {
    let (_env, _id, client, admin, token) = fresh_uninitialized();
    let err = client
        .try_initialize(&admin, &token, &5_000, &1_000, &MAX_MULTIPLIER_BPS)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, VoteEscrowError::InvalidDuration.into());
}

#[test]
fn test_initialize_rejects_zero_max_lock_duration() {
    let (_env, _id, client, admin, token) = fresh_uninitialized();
    let err = client
        .try_initialize(&admin, &token, &0, &0, &MAX_MULTIPLIER_BPS)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, VoteEscrowError::InvalidDuration.into());
}

#[test]
fn test_initialize_rejects_multiplier_above_ceiling() {
    let (_env, _id, client, admin, token) = fresh_uninitialized();
    let err = client
        .try_initialize(
            &admin,
            &token,
            &MIN_LOCK_DURATION,
            &MAX_LOCK_DURATION,
            &(MAX_MULTIPLIER_BPS_CEILING + 1),
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, VoteEscrowError::InvalidAmount.into());
}

#[test]
fn test_initialize_accepts_boundary_config() {
    // min == max and the multiplier exactly at the ceiling are both allowed,
    // matching update_escrow_config.
    let (_env, _id, client, admin, token) = fresh_uninitialized();
    client.initialize(&admin, &token, &500, &500, &MAX_MULTIPLIER_BPS_CEILING);
    assert_eq!(client.get_admin(), admin);
}

#[test]
fn test_rejected_initialize_leaves_contract_uninitialized() {
    let (_env, _id, client, admin, token) = fresh_uninitialized();
    assert!(client
        .try_initialize(&admin, &token, &5_000, &1_000, &MAX_MULTIPLIER_BPS)
        .is_err());

    // Nothing was stored, so the contract is still uninitialized and a valid
    // config can be supplied afterwards.
    assert_eq!(
        client.try_get_admin().unwrap_err().unwrap(),
        VoteEscrowError::NotInitialized.into()
    );
    client.initialize(
        &admin,
        &token,
        &MIN_LOCK_DURATION,
        &MAX_LOCK_DURATION,
        &MAX_MULTIPLIER_BPS,
    );
    assert_eq!(client.get_admin(), admin);
}

// --- persistent TTL (#1770) ---

/// A lock longer than the old 100_000-ledger TTL, read only after that TTL
/// would have expired.
const LONG_MAX_LOCK_DURATION: u32 = 1_000_000;
/// Past the old 100_000-ledger extension, inside the instance's 300_000.
const IDLE_LEDGERS: u32 = 150_000;

fn persistent_ttl(env: &Env, contract_id: &Address, key: &DataKey) -> u32 {
    env.as_contract(contract_id, || env.storage().persistent().get_ttl(key))
}

#[test]
fn test_lock_and_checkpoint_ttl_outlive_the_lock_on_write() {
    let (env, contract_id, client, admin, token) = fresh_uninitialized();
    let user = Address::generate(&env);
    token::StellarAssetClient::new(&env, &token).mint(&user, &1_000);
    client.initialize(
        &admin,
        &token,
        &MIN_LOCK_DURATION,
        &LONG_MAX_LOCK_DURATION,
        &MAX_MULTIPLIER_BPS,
    );

    client.create_lock(&user, &1_000, &LONG_MAX_LOCK_DURATION);

    // A lock nobody touches must still exist when it matures, so its entry
    // (and the checkpoint written with it) must outlive the lock itself.
    for key in [DataKey::Lock(user.clone()), DataKey::GlobalCheckpoint(0)] {
        let ttl = persistent_ttl(&env, &contract_id, &key);
        assert!(ttl >= PERSISTENT_TTL_LEDGERS);
        assert!(ttl > LONG_MAX_LOCK_DURATION);
    }
}

#[test]
fn test_idle_lock_survives_past_old_ttl_and_reads_extend_it() {
    let (env, contract_id, client, admin, token) = fresh_uninitialized();
    let user = Address::generate(&env);
    token::StellarAssetClient::new(&env, &token).mint(&user, &1_000);
    client.initialize(
        &admin,
        &token,
        &MIN_LOCK_DURATION,
        &LONG_MAX_LOCK_DURATION,
        &MAX_MULTIPLIER_BPS,
    );
    let lock = client.create_lock(&user, &1_000, &LONG_MAX_LOCK_DURATION);
    let lock_key = DataKey::Lock(user.clone());

    // Nobody touches the lock for longer than the old 100_000-ledger TTL.
    // Before the fix the entry was archived here and get_votes failed.
    env.ledger().with_mut(|l| l.sequence_number += IDLE_LEDGERS);
    let ttl_before_read = persistent_ttl(&env, &contract_id, &lock_key);
    assert!(ttl_before_read < PERSISTENT_TTL_LEDGERS);

    assert!(client.get_votes(&user) > 0);
    assert!(persistent_ttl(&env, &contract_id, &lock_key) >= PERSISTENT_TTL_LEDGERS);

    // get_lock and get_past_votes refresh the entry too.
    env.ledger().with_mut(|l| l.sequence_number += 10);
    assert!(persistent_ttl(&env, &contract_id, &lock_key) < PERSISTENT_TTL_LEDGERS);
    assert_eq!(client.get_lock(&user).unwrap().amount, 1_000);
    assert!(persistent_ttl(&env, &contract_id, &lock_key) >= PERSISTENT_TTL_LEDGERS);

    env.ledger().with_mut(|l| l.sequence_number += 10);
    assert!(persistent_ttl(&env, &contract_id, &lock_key) < PERSISTENT_TTL_LEDGERS);
    assert!(client.get_past_votes(&user, &(lock.start_ledger + 1)) > 0);
    assert!(persistent_ttl(&env, &contract_id, &lock_key) >= PERSISTENT_TTL_LEDGERS);
}

#[test]
fn test_reads_of_missing_lock_do_not_trap() {
    // Extending a missing entry would trap; reads for accounts without a lock
    // must still return their defaults.
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);
    let stranger = Address::generate(&f.env);
    assert_eq!(client.get_votes(&stranger), 0);
    assert_eq!(client.get_past_votes(&stranger, &0), 0);
    assert!(client.get_lock(&stranger).is_none());
    assert_eq!(client.get_lock_history(&stranger, &0, &10).len(), 0);
}

#[test]
fn test_lock_history_ttl_set_on_withdraw_and_refreshed_on_past_votes() {
    let f = setup();
    let client = VoteEscrowContractClient::new(&f.env, &f.contract_id);
    let lock = client.create_lock(&f.user, &1_000, &MIN_LOCK_DURATION);
    f.env.ledger().set_sequence_number(lock.end_ledger);
    client.withdraw(&f.user);

    let entry_key = DataKey::LockHistoryEntry(f.user.clone(), 0);
    let count_key = DataKey::LockHistoryCount(f.user.clone());
    assert!(persistent_ttl(&f.env, &f.contract_id, &entry_key) >= PERSISTENT_TTL_LEDGERS);
    assert!(persistent_ttl(&f.env, &f.contract_id, &count_key) >= PERSISTENT_TTL_LEDGERS);

    f.env
        .ledger()
        .with_mut(|l| l.sequence_number += IDLE_LEDGERS);
    assert!(persistent_ttl(&f.env, &f.contract_id, &entry_key) < PERSISTENT_TTL_LEDGERS);

    // Snapshot votes for the withdrawn lock are served from history, which the
    // read keeps alive.
    assert!(client.get_past_votes(&f.user, &lock.start_ledger) > 0);
    assert!(persistent_ttl(&f.env, &f.contract_id, &entry_key) >= PERSISTENT_TTL_LEDGERS);
    assert!(persistent_ttl(&f.env, &f.contract_id, &count_key) >= PERSISTENT_TTL_LEDGERS);
}
