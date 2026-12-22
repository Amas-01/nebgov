use super::adapters::mock_adapter::MockAdapter;
use super::{
    TreasuryStrategiesContract, TreasuryStrategiesContractClient, TreasuryStrategiesError,
};
use soroban_sdk::testutils::{Address as _, Ledger as _};
use soroban_sdk::token::StellarAssetClient;
use soroban_sdk::Address;
use soroban_sdk::Env;

const COOLDOWN: u32 = 100;

fn setup() -> (
    Env,
    TreasuryStrategiesContractClient<'static>,
    Address,
    Address,
    Address,
    Address,
) {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(TreasuryStrategiesContract, ());
    let client = TreasuryStrategiesContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let treasury = Address::generate(&env);
    let sac_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(sac_admin.clone())
        .address();

    let sac = StellarAssetClient::new(&env, &token);
    sac.mint(&treasury, &1_000_000);

    client.initialize(&admin, &treasury);

    (env, client, admin, treasury, token, sac_admin)
}

fn register_adapter(env: &Env, client: &TreasuryStrategiesContractClient, admin: &Address, token: &Address, max_allocation_bps: u32) -> (u64, Address) {
    let adapter_id = env.register(MockAdapter, ());
    let strategy_id = client.register_strategy(admin, &adapter_id, token, &max_allocation_bps, &COOLDOWN);
    (strategy_id, adapter_id)
}

#[test]
fn test_register_strategy_rejected_from_non_admin() {
    let (env, client, _admin, _treasury, token, _sac_admin) = setup();
    let intruder = Address::generate(&env);
    let adapter_id = env.register(MockAdapter, ());

    let result = client.try_register_strategy(&intruder, &adapter_id, &token, &10_000, &COOLDOWN);
    assert!(result.is_err());
}

#[test]
fn test_deposit_rejected_from_non_treasury() {
    let (env, client, admin, _treasury, token, sac_admin) = setup();
    register_adapter(&env, &client, &admin, &token, 10_000);

    let intruder = Address::generate(&env);
    let sac = StellarAssetClient::new(&env, &token);
    sac.mint(&intruder, &1_000);

    let result = client.try_deposit(&intruder, &token, &1_000);
    assert!(result.is_err());
    let _ = sac_admin;
}

#[test]
fn test_deposit_routes_to_least_allocated_active_strategy() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_a, _adapter_a) = register_adapter(&env, &client, &admin, &token, 10_000);
    let (strategy_b, _adapter_b) = register_adapter(&env, &client, &admin, &token, 10_000);

    client.deposit(&treasury, &token, &100);
    let alloc_a = client.get_allocation(&strategy_a);
    assert_eq!(alloc_a.amount, 100);

    client.deposit(&treasury, &token, &50);
    let alloc_b = client.get_allocation(&strategy_b);
    assert_eq!(alloc_b.amount, 50);

    let alloc_a_after = client.get_allocation(&strategy_a);
    assert_eq!(alloc_a_after.amount, 100);
}

#[test]
fn test_deposit_respects_max_allocation_bps() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    register_adapter(&env, &client, &admin, &token, 5_000);

    // The treasury holds 1_000_000, so a 5_000 bps strategy may hold 500_000.
    let result = client.try_deposit(&treasury, &token, &500_001);
    assert_eq!(
        result.err().unwrap().unwrap(),
        TreasuryStrategiesError::AllocationCapExceeded.into()
    );
}

#[test]
fn test_single_strategy_below_full_cap_accepts_first_deposit() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, adapter_id) = register_adapter(&env, &client, &admin, &token, 5_000);

    // First deposit into a lone 50% strategy used to fail: its cap was taken
    // from the 100 being deposited rather than from the treasury's funds.
    client.deposit(&treasury, &token, &100);
    assert_eq!(client.get_allocation(&strategy_id).amount, 100);

    // Later deposits fill it up to exactly 50% of treasury funds (1_000_000).
    client.deposit(&treasury, &token, &499_900);
    assert_eq!(client.get_allocation(&strategy_id).amount, 500_000);
    let token_client = soroban_sdk::token::TokenClient::new(&env, &token);
    assert_eq!(token_client.balance(&adapter_id), 500_000);
    assert_eq!(token_client.balance(&treasury), 500_000);

    // One more unit would put it above 50%.
    let result = client.try_deposit(&treasury, &token, &1);
    assert_eq!(
        result.err().unwrap().unwrap(),
        TreasuryStrategiesError::AllocationCapExceeded.into()
    );
}

#[test]
fn test_single_strategy_cap_counts_funds_already_moved_to_strategies_contract() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, _adapter_id) = register_adapter(&env, &client, &admin, &token, 2_500);

    // Multisig flow: the treasury transfers first, then calls deposit. The
    // funds are no longer in the treasury's balance but still count.
    let token_client = soroban_sdk::token::TokenClient::new(&env, &token);
    token_client.transfer(&treasury, &client.address, &250_000);
    client.deposit(&treasury, &token, &250_000);
    assert_eq!(client.get_allocation(&strategy_id).amount, 250_000);

    token_client.transfer(&treasury, &client.address, &1);
    let result = client.try_deposit(&treasury, &token, &1);
    assert_eq!(
        result.err().unwrap().unwrap(),
        TreasuryStrategiesError::AllocationCapExceeded.into()
    );
}

#[test]
fn test_two_strategies_share_treasury_funds_under_their_caps() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_a, _adapter_a) = register_adapter(&env, &client, &admin, &token, 3_000);
    let (strategy_b, _adapter_b) = register_adapter(&env, &client, &admin, &token, 3_000);

    // Each 30% strategy may hold 300_000 of the treasury's 1_000_000.
    client.deposit(&treasury, &token, &300_000);
    assert_eq!(client.get_allocation(&strategy_a).amount, 300_000);

    // A is full, so routing skips it even though B is the least allocated.
    client.deposit(&treasury, &token, &300_000);
    assert_eq!(client.get_allocation(&strategy_b).amount, 300_000);

    // Both are at 30%; nothing more fits.
    let result = client.try_deposit(&treasury, &token, &1);
    assert_eq!(
        result.err().unwrap().unwrap(),
        TreasuryStrategiesError::AllocationCapExceeded.into()
    );
    assert_eq!(client.get_allocation(&strategy_a).amount, 300_000);
    assert_eq!(client.get_allocation(&strategy_b).amount, 300_000);
}

#[test]
fn test_two_strategies_route_past_a_full_strategy() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_a, _adapter_a) = register_adapter(&env, &client, &admin, &token, 1_000);
    let (strategy_b, _adapter_b) = register_adapter(&env, &client, &admin, &token, 6_000);

    // A is capped at 100_000, B at 600_000.
    client.deposit(&treasury, &token, &100_000);
    assert_eq!(client.get_allocation(&strategy_a).amount, 100_000);
    client.deposit(&treasury, &token, &150_000);
    assert_eq!(client.get_allocation(&strategy_b).amount, 150_000);

    // A (100_000) is now the least allocated but full, so B takes the deposit.
    client.deposit(&treasury, &token, &10_000);
    assert_eq!(client.get_allocation(&strategy_a).amount, 100_000);
    assert_eq!(client.get_allocation(&strategy_b).amount, 160_000);
}

#[test]
fn test_deposit_with_no_active_strategy_panics() {
    let (_env, client, _admin, treasury, token, _sac_admin) = setup();
    let result = client.try_deposit(&treasury, &token, &1_000);
    assert!(result.is_err());
}

#[test]
fn test_request_withdrawal_exceeding_allocation_panics() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, _adapter_id) = register_adapter(&env, &client, &admin, &token, 10_000);
    client.deposit(&treasury, &token, &100);

    let result = client.try_request_withdrawal(&treasury, &strategy_id, &200);
    assert!(result.is_err());
}

#[test]
fn test_claim_withdrawal_before_claimable_panics() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, _adapter_id) = register_adapter(&env, &client, &admin, &token, 10_000);
    client.deposit(&treasury, &token, &100);

    let withdrawal_id = client.request_withdrawal(&treasury, &strategy_id, &100);
    let result = client.try_claim_withdrawal(&withdrawal_id);
    assert!(result.is_err());
}

#[test]
fn test_claim_withdrawal_after_cooldown_succeeds() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, _adapter_id) = register_adapter(&env, &client, &admin, &token, 10_000);
    client.deposit(&treasury, &token, &100);

    let withdrawal_id = client.request_withdrawal(&treasury, &strategy_id, &100);

    env.ledger()
        .with_mut(|ledger| ledger.sequence_number += COOLDOWN + 1);

    let treasury_balance_before = soroban_sdk::token::TokenClient::new(&env, &token).balance(&treasury);
    client.claim_withdrawal(&withdrawal_id);
    let treasury_balance_after = soroban_sdk::token::TokenClient::new(&env, &token).balance(&treasury);
    assert_eq!(treasury_balance_after - treasury_balance_before, 100);

    let result = client.try_claim_withdrawal(&withdrawal_id);
    assert!(result.is_err());
}

#[test]
fn test_claim_withdrawal_handles_adapter_loss() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, adapter_id) = register_adapter(&env, &client, &admin, &token, 10_000);
    client.deposit(&treasury, &token, &100);

    let token_client = soroban_sdk::token::TokenClient::new(&env, &token);
    let held = token_client.balance(&adapter_id);
    token_client.transfer(&adapter_id, &treasury, &(held - 40));

    let withdrawal_id = client.request_withdrawal(&treasury, &strategy_id, &100);
    env.ledger()
        .with_mut(|ledger| ledger.sequence_number += COOLDOWN + 1);

    let treasury_balance_before = token_client.balance(&treasury);
    client.claim_withdrawal(&withdrawal_id);
    let treasury_balance_after = token_client.balance(&treasury);
    assert_eq!(treasury_balance_after - treasury_balance_before, 40);

    // Principal accounting should be fully cleared even when payout is less than principal.
    assert_eq!(client.get_token_balance(&token), 0);
    let alloc = client.get_allocation(&strategy_id);
    assert_eq!(alloc.amount, 0);
}

#[test]
fn test_claim_withdrawal_handles_adapter_yield_and_keeps_principal_accounting() {
    use soroban_sdk::{contract, contractimpl, contracttype, token as tok};

    #[contracttype]
    enum YieldKey { Principal }

    #[contract]
    struct YieldAdapter;
    #[contractimpl]
    impl YieldAdapter {
        pub fn adapter_deposit(env: Env, caller: Address, token: Address, amount: i128) {
            caller.require_auth();
            let p: i128 = env.storage().instance().get(&YieldKey::Principal).unwrap_or(0);
            env.storage().instance().set(&YieldKey::Principal, &(p + amount));
            let _ = token;
        }
        pub fn adapter_withdraw(env: Env, caller: Address, token: Address, amount: i128) -> i128 {
            caller.require_auth();
            let p: i128 = env.storage().instance().get(&YieldKey::Principal).unwrap_or(0);
            let payout = amount + 10; // simulate yield
            let payout = payout.min(tok::TokenClient::new(&env, &token).balance(&env.current_contract_address()));
            tok::TokenClient::new(&env, &token).transfer(&env.current_contract_address(), &caller, &payout);
            env.storage().instance().set(&YieldKey::Principal, &(p - amount));
            payout
        }
        pub fn adapter_balance(env: Env, token: Address) -> i128 {
            tok::TokenClient::new(&env, &token).balance(&env.current_contract_address())
        }
    }

    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let adapter_id = env.register(YieldAdapter, ());
    let strategy_id = client.register_strategy(&admin, &adapter_id, &token, &10_000u32, &COOLDOWN);
    client.deposit(&treasury, &token, &100);

    // Fund adapter extra to cover yield payout.
    let sac = StellarAssetClient::new(&env, &token);
    sac.mint(&adapter_id, &10);

    let withdrawal_id = client.request_withdrawal(&treasury, &strategy_id, &100);
    env.ledger().with_mut(|ledger| ledger.sequence_number += COOLDOWN + 1);

    let token_client = soroban_sdk::token::TokenClient::new(&env, &token);
    let before = token_client.balance(&treasury);
    client.claim_withdrawal(&withdrawal_id);
    let after = token_client.balance(&treasury);

    let payout = after - before;
    assert_eq!(payout, 110); // principal + yield
    // Tracked principal total must be reduced by requested principal only.
    assert_eq!(client.get_token_balance(&token), 0);

    // A new deposit should still be allowed by allocation cap logic (based on tracked principal).
    client.deposit(&treasury, &token, &100);
    assert_eq!(client.get_token_balance(&token), 100);
}

#[test]
fn test_deactivate_strategy_blocks_deposits_not_withdrawals() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    let (strategy_id, _adapter_id) = register_adapter(&env, &client, &admin, &token, 10_000);
    client.deposit(&treasury, &token, &100);

    client.deactivate_strategy(&admin, &strategy_id);

    let deposit_result = client.try_deposit(&treasury, &token, &50);
    assert!(deposit_result.is_err());

    let withdrawal_id = client.request_withdrawal(&treasury, &strategy_id, &100);
    env.ledger()
        .with_mut(|ledger| ledger.sequence_number += COOLDOWN + 1);
    client.claim_withdrawal(&withdrawal_id);
}

#[test]
fn test_get_total_value_sums_across_strategies() {
    let (env, client, admin, treasury, token, _sac_admin) = setup();
    register_adapter(&env, &client, &admin, &token, 10_000);
    register_adapter(&env, &client, &admin, &token, 10_000);

    client.deposit(&treasury, &token, &100);
    client.deposit(&treasury, &token, &60);

    let total = client.get_total_value(&token);
    assert_eq!(total, 160);
}

#[test]
#[should_panic(expected = "Error(Contract, #12)")]
fn test_register_strategy_rejects_invalid_max_allocation_bps() {
    let (env, client, admin, _treasury, token, _sac_admin) = setup();
    let adapter_id = env.register(MockAdapter, ());
    client.register_strategy(&admin, &adapter_id, &token, &10_001, &COOLDOWN);
}

#[test]
fn test_get_treasury_returns_configured_treasury() {
    let (_env, client, _admin, treasury, _token, _sac_admin) = setup();
    assert_eq!(client.get_treasury(), treasury);
}
#[test]
fn test_deposit_via_real_treasury_multisig_without_mock_all_auths() {
    use soroban_sdk::testutils::{MockAuth, MockAuthInvoke};
    use soroban_sdk::xdr::ToXdr;
    use soroban_sdk::{vec, IntoVal, Symbol, Val};
    use sorogov_treasury::{TreasuryContract, TreasuryContractClient};

    let env = Env::default();
    // Intentionally no env.mock_all_auths().

    let admin = Address::generate(&env);
    let owner = Address::generate(&env);
    let sac_admin = Address::generate(&env);

    let token = env
        .register_stellar_asset_contract_v2(sac_admin.clone())
        .address();
    let token_admin = StellarAssetClient::new(&env, &token);

    let treasury_id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &treasury_id);

    let strategies_id = env.register(TreasuryStrategiesContract, ());
    let strategies = TreasuryStrategiesContractClient::new(&env, &strategies_id);

    let adapter_id = env.register(super::adapters::mock_adapter::MockAdapter, ());

    // Setup (explicit auths, no blanket mock).
    env.mock_auths(&[MockAuth {
        address: &sac_admin,
        invoke: &MockAuthInvoke {
            contract: &token,
            fn_name: "mint",
            args: vec![&env, treasury_id.clone().into_val(&env), 1_000_i128.into_val(&env)],
            sub_invokes: &[],
        },
    }]);
    token_admin.mint(&treasury_id, &1_000);

    env.mock_auths(&[MockAuth {
        address: &admin,
        invoke: &MockAuthInvoke {
            contract: &strategies_id,
            fn_name: "initialize",
            args: vec![&env, admin.clone().into_val(&env), treasury_id.clone().into_val(&env)],
            sub_invokes: &[],
        },
    }]);
    strategies.initialize(&admin, &treasury_id);

    env.mock_auths(&[MockAuth {
        address: &admin,
        invoke: &MockAuthInvoke {
            contract: &strategies_id,
            fn_name: "register_strategy",
            args: vec![
                &env,
                admin.clone().into_val(&env),
                adapter_id.clone().into_val(&env),
                token.clone().into_val(&env),
                10_000_u32.into_val(&env),
                0_u32.into_val(&env),
            ],
            sub_invokes: &[],
        },
    }]);
    let strategy_id = strategies.register_strategy(&admin, &adapter_id, &token, &10_000, &0);

    // Initialize real treasury multisig (1-of-1).
    let mut owners = soroban_sdk::Vec::new(&env);
    owners.push_back(owner.clone());
    let governor = Address::generate(&env);
    env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &treasury_id,
            fn_name: "initialize",
            args: vec![
                &env,
                owner.clone().into_val(&env),
                owners.clone().into_val(&env),
                1_u32.into_val(&env),
                governor.clone().into_val(&env),
            ],
            sub_invokes: &[],
        },
    }]);
    treasury.initialize(&owner, &owners, &1, &governor);

    // 1) Treasury multisig executes token.transfer(treasury, strategies, amount)
    // so funds are present for a pull-based deposit accounting step.
    let transfer_args: soroban_sdk::Vec<Val> = vec![
        &env,
        treasury_id.clone().into_val(&env),
        strategies_id.clone().into_val(&env),
        200_i128.into_val(&env),
    ];
    let transfer_data = transfer_args.to_xdr(&env);
    let transfer_fn = Symbol::new(&env, "transfer");

    let submit_transfer_args = vec![
        &env,
        owner.clone().into_val(&env),
        token.clone().into_val(&env),
        transfer_fn.clone().into_val(&env),
        transfer_data.clone().into_val(&env),
    ];
    env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &treasury_id,
            fn_name: "submit",
            args: submit_transfer_args,
            sub_invokes: &[],
        },
    }]);
    let transfer_tx_id = treasury.submit(&owner, &token, &transfer_fn, &transfer_data);

    env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &treasury_id,
            fn_name: "approve",
            args: vec![&env, owner.clone().into_val(&env), transfer_tx_id.into_val(&env)],
            sub_invokes: &[MockAuthInvoke {
                contract: &token,
                fn_name: "transfer",
                args: vec![
                    &env,
                    treasury_id.clone().into_val(&env),
                    strategies_id.clone().into_val(&env),
                    200_i128.into_val(&env),
                ],
                sub_invokes: &[],
            }],
        },
    }]);
    treasury.approve(&owner, &transfer_tx_id);

    // 2) Treasury multisig executes treasury_strategies.deposit(treasury, token, amount)
    let deposit_args: soroban_sdk::Vec<Val> = vec![
        &env,
        treasury_id.clone().into_val(&env),
        token.clone().into_val(&env),
        200_i128.into_val(&env),
    ];
    let deposit_data = deposit_args.to_xdr(&env);
    let deposit_fn = Symbol::new(&env, "deposit");

    let submit_deposit_args = vec![
        &env,
        owner.clone().into_val(&env),
        strategies_id.clone().into_val(&env),
        deposit_fn.clone().into_val(&env),
        deposit_data.clone().into_val(&env),
    ];
    env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &treasury_id,
            fn_name: "submit",
            args: submit_deposit_args,
            sub_invokes: &[],
        },
    }]);
    let deposit_tx_id = treasury.submit(&owner, &strategies_id, &deposit_fn, &deposit_data);

    env.mock_auths(&[MockAuth {
        address: &owner,
        invoke: &MockAuthInvoke {
            contract: &treasury_id,
            fn_name: "approve",
            args: vec![&env, owner.clone().into_val(&env), deposit_tx_id.into_val(&env)],
            sub_invokes: &[MockAuthInvoke {
                contract: &strategies_id,
                fn_name: "deposit",
                args: vec![
                    &env,
                    treasury_id.clone().into_val(&env),
                    token.clone().into_val(&env),
                    200_i128.into_val(&env),
                ],
                sub_invokes: &[],
            }],
        },
    }]);
    treasury.approve(&owner, &deposit_tx_id);

    let allocation = strategies.get_allocation(&strategy_id);
    assert_eq!(allocation.amount, 200);

    let token_client = soroban_sdk::token::TokenClient::new(&env, &token);
    assert_eq!(token_client.balance(&strategies_id), 200);
    assert_eq!(token_client.balance(&treasury_id), 800);
}

