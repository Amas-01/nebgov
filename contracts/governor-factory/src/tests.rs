use super::*;
use soroban_sdk::{testutils::{storage::Persistent as _, Address as _, Ledger as _}, token, Address, BytesN, Env};

use sorogov_governor::GovernorContract;
use sorogov_timelock::TimelockContract;
use sorogov_token_votes::TokenVotesContract;

// Import the WASM binaries for the contracts we want to deploy.
// These are built via `stellar contract build`
mod wasm {
    soroban_sdk::contractimport!(file = "../../target/wasm32v1-none/release/sorogov_governor.wasm");
}

mod timelock_wasm {
    soroban_sdk::contractimport!(file = "../../target/wasm32v1-none/release/sorogov_timelock.wasm");
}

mod token_votes_wasm {
    soroban_sdk::contractimport!(
        file = "../../target/wasm32v1-none/release/sorogov_token_votes.wasm"
    );
}

/// Helper: upload WASMs to the test environment and return their hashes.
fn upload_wasms(env: &Env) -> (BytesN<32>, BytesN<32>, BytesN<32>) {
    let governor_hash = env.deployer().upload_contract_wasm(wasm::WASM);
    let timelock_hash = env.deployer().upload_contract_wasm(timelock_wasm::WASM);
    let token_votes_hash = env.deployer().upload_contract_wasm(token_votes_wasm::WASM);
    (governor_hash, timelock_hash, token_votes_hash)
}

/// Build deploy settings with the treasury fields defaulted to "no treasury".
fn deploy_settings(
    guardian: &Address,
    voting_delay: u32,
    voting_period: u32,
    quorum_numerator: u32,
    proposal_threshold: i128,
    timelock_delay: u64,
    vote_type: u32,
    proposal_grace_period: u32,
) -> DeploySettings {
    DeploySettings {
        voting_delay,
        voting_period,
        quorum_numerator,
        proposal_threshold,
        timelock_delay,
        guardian: guardian.clone(),
        vote_type,
        proposal_grace_period,
        execution_window: 1_209_600,
        treasury_owners: None,
        treasury_threshold: None,
    }
}

// ─── GovernorDeployed event ───────────────────────────────────────────────────

#[test]
fn test_deploy_emits_governor_deployed_event_with_all_addresses() {
    use crate::events::GovernorDeployedEvent;
    use soroban_sdk::testutils::Events;
    use soroban_sdk::TryIntoVal;

    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);
    let guardian = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    env.ledger().with_mut(|l| l.timestamp = 12_345);

    let id = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 3600, 1, 120_960),
    );

    // Capture events before any further contract calls (each call resets the event buffer)
    let events = env.events().all();
    let (_, _, event_data) = events
        .iter()
        .find(|(addr, _, _)| *addr == factory_id)
        .expect("expected a GovernorDeployed event from the factory");

    let entry = factory.get_governor(&id);

    let decoded: GovernorDeployedEvent = event_data
        .try_into_val(&env)
        .expect("event data should decode as GovernorDeployedEvent");

    assert_eq!(decoded.id, id);
    assert_eq!(decoded.governor, entry.governor);
    assert_eq!(decoded.timelock, entry.timelock);
    assert_eq!(decoded.token_votes, entry.token);
    assert_eq!(decoded.deployer, deployer);
    assert_eq!(decoded.timestamp, 12_345);
}



#[test]
#[should_panic(expected = "already initialized")]
fn test_initialize_twice_panics() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let admin = Address::generate(&env);
    let hash = BytesN::from_array(&env, &[0u8; 32]);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    factory.initialize(&admin, &hash, &hash, &hash);
    // Second call must panic
    factory.initialize(&admin, &hash, &hash, &hash);
}
// ─── deploy full stack ────────────────────────────────────────────────────────

#[test]
fn test_deploy_full_stack() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    // Register the sibling contracts so their WASM is available in the env.
    // We don't need the returned addresses here; we just need the WASM hash.
    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env); // underlying SEP-41 token placeholder

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);
    assert_eq!(factory.governor_count(), 0);

    // Deploy a governance stack
    let guardian = Address::generate(&env);
    let id = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 1000, 3600, 1, 120_960),
    );

    assert_eq!(id, 1);
    assert_eq!(factory.governor_count(), 1);

    let key = DataKey::Governor(id);
    let ttl_at_write =
        env.as_contract(&factory_id, || env.storage().persistent().get_ttl(&key));
    assert!(ttl_at_write >= GOVERNOR_TTL_LEDGERS);

    // Verify the stored entry
    let entry = factory.get_governor(&id);
    assert_eq!(entry.id, 1);
    assert_eq!(entry.deployer, deployer);

    // All three addresses must be distinct and non-zero (non-factory)
    assert_ne!(entry.governor, factory_id);
    assert_ne!(entry.timelock, factory_id);
    assert_ne!(entry.token, factory_id);
    assert_ne!(entry.governor, entry.timelock);
    assert_ne!(entry.governor, entry.token);
    assert_ne!(entry.timelock, entry.token);

    // --- Cross-check initialisation via the sibling contract clients ---
    let timelock_client = sorogov_timelock::TimelockContractClient::new(&env, &entry.timelock);
    // Governor is correctly wired as the timelock's governor
    assert_eq!(timelock_client.governor(), entry.governor);
    // min_delay was set to the value we passed in
    assert_eq!(timelock_client.min_delay(), 3600u64);

    let governor_client = sorogov_governor::GovernorContractClient::new(&env, &entry.governor);
    assert_eq!(governor_client.voting_delay(), 100u32);
    assert_eq!(governor_client.voting_period(), 1000u32);
    assert_eq!(governor_client.proposal_threshold(), 1000i128);

    let votes_client = sorogov_token_votes::TokenVotesContractClient::new(&env, &entry.token);
    // token-votes was initialised with the caller-supplied SEP-41 token address
    assert_eq!(votes_client.token(), token);

    // Keep instance storage alive while the persistent registry entry nears
    // expiry, then verify get_governor refreshes that entry's TTL.
    env.ledger()
        .with_mut(|ledger| ledger.sequence_number += GOVERNOR_TTL_LEDGERS - 10);
    env.as_contract(&factory_id, || {
        env.storage()
            .instance()
            .extend_ttl(1, GOVERNOR_TTL_LEDGERS);
    });
    let entry_ttl_before_read =
        env.as_contract(&factory_id, || env.storage().persistent().get_ttl(&key));
    assert!(entry_ttl_before_read <= 10);
    assert_eq!(factory.get_governor(&id).id, id);
    let entry_ttl_after_read =
        env.as_contract(&factory_id, || env.storage().persistent().get_ttl(&key));
    assert!(entry_ttl_after_read >= GOVERNOR_TTL_LEDGERS);
}

#[test]
fn test_estimate_deploy_cost_returns_three_contract_reserve() {
    let env = Env::default();
    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    assert_eq!(factory.estimate_deploy_cost(), 15_000_000i128);
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn test_deploy_rejects_insufficient_native_balance_before_deploy() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);
    let native_sac = env.register_stellar_asset_contract_v2(admin.clone());

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);
    factory.set_native_token(&admin, &native_sac.address());

    let guardian = Address::generate(&env);
    factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 3600, 1, 120_960),
    );
}

#[test]
fn test_deploy_allows_sufficient_native_balance() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);
    let native_sac = env.register_stellar_asset_contract_v2(admin.clone());
    let native_admin = token::StellarAssetClient::new(&env, &native_sac.address());

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);
    factory.set_native_token(&admin, &native_sac.address());
    native_admin.mint(&deployer, &factory.estimate_deploy_cost());

    let guardian = Address::generate(&env);
    let id = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 3600, 1, 120_960),
    );

    assert_eq!(id, 1);
}

// ─── second deploy produces a distinct stack ──────────────────────────────────

#[test]
fn test_second_deploy_has_different_addresses() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    let id1 = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 86400, 1, 120_960),
    );
    let id2 = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 200, 2000, 40, 0, 43200, 1, 120_960),
    );

    assert_eq!(id1, 1);
    assert_eq!(id2, 2);
    assert_eq!(factory.governor_count(), 2);

    let e1 = factory.get_governor(&id1);
    let e2 = factory.get_governor(&id2);

    assert_eq!(e1.id, 1);
    assert_eq!(e2.id, 2);

    let first_page = factory.get_all_governors(&0, &1);
    assert_eq!(first_page.len(), 1);
    assert_eq!(first_page.get(0).unwrap().id, id1);
    let second_page = factory.get_all_governors(&1, &10);
    assert_eq!(second_page.len(), 1);
    assert_eq!(second_page.get(0).unwrap().id, id2);
    assert!(factory.get_all_governors(&2, &10).is_empty());
}

// ─── settings validation tests (issue #477) ───────────────────────────────────

#[test]
#[should_panic(expected = "Error(Contract, #1)")]
fn test_deploy_rejects_zero_voting_period() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 0, 50, 0, 3600, 1, 120_960),
    );
}

#[test]
fn test_deploy_accepts_zero_quorum_numerator() {
    // quorum_numerator == 0 is valid: the governor contract short-circuits to 0
    // (any positive vote count satisfies quorum), useful for signaling protocols.
    // The factory must not block this valid configuration.
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    let id = factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 0, 0, 3600, 1, 120_960),
    );
    assert_eq!(id, 1, "deploy with quorum_numerator=0 must succeed");
    assert_eq!(factory.governor_count(), 1);
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn test_deploy_rejects_quorum_numerator_above_100() {
    // quorum_numerator > 100 is invalid: the governor's validate_settings also
    // rejects values above 100 (it would mean more than 100% of supply required).
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 101, 0, 3600, 1, 120_960),
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #3)")]
fn test_deploy_rejects_zero_timelock_delay() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 0, 1, 120_960),
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4)")]
fn test_deploy_rejects_invalid_vote_type() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    env.register(GovernorContract, ());
    env.register(TimelockContract, ());
    env.register(TokenVotesContract, ());

    let (governor_hash, timelock_hash, token_votes_hash) = upload_wasms(&env);

    let admin = Address::generate(&env);
    let deployer = Address::generate(&env);
    let token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &governor_hash, &timelock_hash, &token_votes_hash);

    let guardian = Address::generate(&env);
    factory.deploy(
        &deployer,
        &token,
        &deploy_settings(&guardian, 100, 1000, 50, 0, 3600, 99, 120_960),
    );
}

#[test]
fn test_set_native_token_before_initialize_returns_typed_error() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let native_token = Address::generate(&env);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);

    assert!(matches!(
        factory.try_set_native_token(&admin, &native_token),
        Err(Ok(e)) if e == FactoryError::NotInitialized.into()
    ));
}

#[test]
fn test_update_wasm_hashes_updates_factory_configuration() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let old_hash = BytesN::from_array(&env, &[1u8; 32]);
    let new_governor_hash = BytesN::from_array(&env, &[2u8; 32]);
    let new_timelock_hash = BytesN::from_array(&env, &[3u8; 32]);
    let new_token_votes_hash = BytesN::from_array(&env, &[4u8; 32]);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &old_hash, &old_hash, &old_hash);

    factory.update_wasm_hashes(
        &admin,
        &new_governor_hash,
        &new_timelock_hash,
        &new_token_votes_hash,
    );

    env.as_contract(&factory_id, || {
        assert_eq!(
            env.storage()
                .instance()
                .get::<_, BytesN<32>>(&DataKey::GovernorWasm),
            Some(new_governor_hash)
        );
        assert_eq!(
            env.storage()
                .instance()
                .get::<_, BytesN<32>>(&DataKey::TimelockWasm),
            Some(new_timelock_hash)
        );
        assert_eq!(
            env.storage()
                .instance()
                .get::<_, BytesN<32>>(&DataKey::TokenVotesWasm),
            Some(new_token_votes_hash)
        );
    });
}

#[test]
#[should_panic(expected = "not admin")]
fn test_update_wasm_hashes_rejects_non_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let non_admin = Address::generate(&env);
    let old_hash = BytesN::from_array(&env, &[1u8; 32]);
    let new_hash = BytesN::from_array(&env, &[2u8; 32]);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &old_hash, &old_hash, &old_hash);

    factory.update_wasm_hashes(&non_admin, &new_hash, &new_hash, &new_hash);
}

#[test]
fn test_get_governor_unknown_id_returns_typed_error() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let hash = BytesN::from_array(&env, &[0u8; 32]);

    let factory_id = env.register(GovernorFactoryContract, ());
    let factory = GovernorFactoryContractClient::new(&env, &factory_id);
    factory.initialize(&admin, &hash, &hash, &hash);

    assert!(matches!(
        factory.try_get_governor(&42u64),
        Err(Ok(e)) if e == FactoryError::GovernorNotFound.into()
    ));
}

#[test]
fn test_deploy_missing_wasm_returns_typed_error() {
    let keys = [
        DataKey::GovernorWasm,
        DataKey::TimelockWasm,
        DataKey::TokenVotesWasm,
    ];

    for key in keys {
        let env = Env::default();
        env.mock_all_auths_allowing_non_root_auth();

        let admin = Address::generate(&env);
        let deployer = Address::generate(&env);
        let token = Address::generate(&env);
        let guardian = Address::generate(&env);
        let hash = BytesN::from_array(&env, &[0u8; 32]);

        let factory_id = env.register(GovernorFactoryContract, ());
        let factory = GovernorFactoryContractClient::new(&env, &factory_id);
        factory.initialize(&admin, &hash, &hash, &hash);

        env.as_contract(&factory_id, || {
            env.storage().instance().remove(&key);
        });

        assert!(matches!(
            factory.try_deploy(
                &deployer,
                &token,
                &deploy_settings(&guardian, 100, 1000, 50, 0, 3600, 1, 120_960),
            ),
            Err(Ok(e)) if e == FactoryError::WasmNotFound.into()
        ));
    }
}
