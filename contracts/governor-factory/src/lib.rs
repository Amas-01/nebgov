#![no_std]
#![allow(clippy::too_many_arguments)]
#![allow(deprecated)]

use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, contracttype, token, Address, BytesN,
    Env, Vec,
};

mod events;
use events::{emit_governor_deployed, emit_native_token_updated, emit_wasm_hashes_updated};

const DEPLOYED_CONTRACT_COUNT: i128 = 3;
const MIN_CONTRACT_RESERVE_STROOPS: i128 = 5_000_000;
const GOVERNOR_TTL_LEDGERS: u32 = 3_110_400;

/// Error codes returned by the governor factory.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FactoryError {
    InvalidVotingPeriod = 1,
    InvalidQuorumNumerator = 2,
    InvalidTimelockDelay = 3,
    InvalidVoteType = 4,
    InsufficientBalance = 5,
    WasmNotFound = 6,
    NotInitialized = 7,
    GovernorNotFound = 8,
    InvalidExecutionWindow = 9,
}

#[contracttype]
#[derive(Clone)]
pub enum VoteType {
    Simple,
    Extended,
    Quadratic,
}

/// Registry entry for a deployed governor.
#[contracttype]
#[derive(Clone)]
pub struct GovernorEntry {
    pub id: u64,
    pub governor: Address,
    pub timelock: Address,
    pub token: Address,
    /// WASM hash the governor contract was deployed from.
    pub governor_wasm: BytesN<32>,
    /// WASM hash the timelock contract was deployed from.
    pub timelock_wasm: BytesN<32>,
    /// WASM hash the token-votes contract was deployed from.
    pub token_votes_wasm: BytesN<32>,
    /// Treasury deployed alongside the stack, if requested.
    pub treasury: Option<Address>,
    pub deployer: Address,
}

/// Parameters for `deploy`. Grouped into a struct because Soroban contract
/// functions are limited to 10 arguments.
#[contracttype]
#[derive(Clone)]
pub struct DeploySettings {
    pub voting_delay: u32,
    pub voting_period: u32,
    pub quorum_numerator: u32,
    pub proposal_threshold: i128,
    pub timelock_delay: u64,
    pub guardian: Address,
    pub vote_type: u32, // 0=Simple, 1=Extended, 2=Quadratic
    pub proposal_grace_period: u32,
    /// How long a ready timelock operation stays executable (seconds).
    pub execution_window: u64,
    /// When set (and a treasury WASM is configured), a treasury is deployed
    /// and initialized with these owners. `treasury_threshold` defaults to
    /// `owners.len()` when omitted.
    pub treasury_owners: Option<Vec<Address>>,
    pub treasury_threshold: Option<u32>,
}

#[contracttype]
pub enum DataKey {
    GovernorCount,
    Governor(u64),
    GovernorWasm,
    TimelockWasm,
    TokenVotesWasm,
    TreasuryWasm,
    Admin,
    NativeToken,
}

#[contractclient(name = "TokenVotesClient")]
pub trait TokenVotesTrait {
    fn initialize(env: Env, admin: Address, token: Address);
}

#[contractclient(name = "TimelockClient")]
pub trait TimelockTrait {
    fn initialize(
        env: Env,
        admin: Address,
        governor: Address,
        min_delay: u64,
        execution_window: u64,
    );
}

#[contractclient(name = "TreasuryInitClient")]
pub trait TreasuryInitTrait {
    fn initialize(
        env: Env,
        admin: Address,
        owners: Vec<Address>,
        threshold: u32,
        governor: Address,
    );
}

#[contractclient(name = "GovernorClient")]
pub trait GovernorTrait {
    fn initialize(
        env: Env,
        admin: Address,
        votes_token: Address,
        timelock: Address,
        voting_delay: u32,
        voting_period: u32,
        quorum_numerator: u32,
        proposal_threshold: i128,
        guardian: Address,
        vote_type: VoteType,
        proposal_grace_period: u32,
    );
    fn set_initial_config(
        env: Env,
        admin: Address,
        max_calldata_size: u32,
        proposal_cooldown: u32,
        max_proposals_per_period: u32,
    );
}

#[contract]
pub struct GovernorFactoryContract;

#[contractimpl]
impl GovernorFactoryContract {
    /// Initialize factory with contract WASM hashes.
    pub fn initialize(
        env: Env,
        admin: Address,
        governor_wasm: BytesN<32>,
        timelock_wasm: BytesN<32>,
        token_votes_wasm: BytesN<32>,
    ) {
        if env.storage().instance().has(&DataKey::Admin) {
            env.panic_with_error(FactoryError::AlreadyInitialized);
        }
        admin.require_auth();
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&DataKey::GovernorWasm, &governor_wasm);
        env.storage()
            .instance()
            .set(&DataKey::TimelockWasm, &timelock_wasm);
        env.storage()
            .instance()
            .set(&DataKey::TokenVotesWasm, &token_votes_wasm);
        env.storage().instance().set(&DataKey::GovernorCount, &0u64);
    }

    /// Update WASM hashes for deployed contracts. Allows upgrading to fixed/newer versions.
    pub fn update_wasm_hashes(
        env: Env,
        admin: Address,
        governor_wasm: BytesN<32>,
        timelock_wasm: BytesN<32>,
        token_votes_wasm: BytesN<32>,
    ) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::NotInitialized));
        if admin != stored_admin {
            env.panic_with_error(FactoryError::NotAdmin);
        }

        env.storage()
            .instance()
            .set(&DataKey::GovernorWasm, &governor_wasm);
        env.storage()
            .instance()
            .set(&DataKey::TimelockWasm, &timelock_wasm);
        env.storage()
            .instance()
            .set(&DataKey::TokenVotesWasm, &token_votes_wasm);

        emit_wasm_hashes_updated(
            &env,
            &admin,
            &governor_wasm,
            &timelock_wasm,
            &token_votes_wasm,
        );
    }

    /// Configure the treasury WASM hash used when `deploy` is asked to also
    /// stand up a treasury. Pass `None` to disable treasury deployments.
    pub fn set_treasury_wasm(env: Env, admin: Address, treasury_wasm: Option<BytesN<32>>) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::NotInitialized));
        if admin != stored_admin {
            panic!("not admin");
        }

        match treasury_wasm {
            Some(hash) => env.storage().instance().set(&DataKey::TreasuryWasm, &hash),
            None => env.storage().instance().remove(&DataKey::TreasuryWasm),
        };
    }

    /// Return the configured treasury WASM hash, if treasury deployments are enabled.
    pub fn treasury_wasm(env: Env) -> Option<BytesN<32>> {
        env.storage().instance().get(&DataKey::TreasuryWasm)
    }

    /// Configure the network native asset token contract used for deployer
    /// balance preflight checks.
    pub fn set_native_token(env: Env, admin: Address, native_token: Address) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::NotInitialized));
        if admin != stored_admin {
            env.panic_with_error(FactoryError::NotAdmin);
        }

        env.storage()
            .instance()
            .set(&DataKey::NativeToken, &native_token);

        emit_native_token_updated(&env, &admin, &native_token);
    }

    /// Return the configured native asset token contract, if any.
    pub fn native_token(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::NativeToken)
    }

    /// Estimate the minimum XLM reserve required to deploy the three-contract
    /// governor stack.
    pub fn estimate_deploy_cost(_env: Env) -> i128 {
        DEPLOYED_CONTRACT_COUNT * MIN_CONTRACT_RESERVE_STROOPS
    }

    /// Deploy a new governor + timelock pair and register it.
    pub fn deploy(env: Env, deployer: Address, token: Address, settings: DeploySettings) -> u64 {
        deployer.require_auth();

        let DeploySettings {
            voting_delay,
            voting_period,
            quorum_numerator,
            proposal_threshold,
            timelock_delay,
            guardian,
            vote_type,
            proposal_grace_period,
            execution_window,
            treasury_owners,
            treasury_threshold,
        } = settings;

        // Validate settings before deploying so misconfigured governors are
        // rejected before any contract deployment takes place.
        if voting_period == 0 {
            env.panic_with_error(FactoryError::InvalidVotingPeriod);
        }
        // quorum_numerator == 0 is intentionally valid: the governor contract handles it
        // by returning 0 (any positive vote count satisfies quorum), useful for signaling
        // protocols and prediction markets. Only reject values above 100 (the governor's
        // own validate_settings ceiling).
        if quorum_numerator > 100 {
            env.panic_with_error(FactoryError::InvalidQuorumNumerator);
        }
        if timelock_delay == 0 {
            env.panic_with_error(FactoryError::InvalidTimelockDelay);
        }
        if vote_type > 2 {
            env.panic_with_error(FactoryError::InvalidVoteType);
        }
        if execution_window == 0 {
            env.panic_with_error(FactoryError::InvalidExecutionWindow);
        }
        let treasury_wasm: Option<BytesN<32>> =
            env.storage().instance().get(&DataKey::TreasuryWasm);
        if treasury_owners.is_some() && treasury_wasm.is_none() {
            env.panic_with_error(FactoryError::WasmNotFound);
        }
        Self::require_sufficient_deploy_balance(&env, &deployer);

        let count: u64 = env
            .storage()
            .instance()
            .get(&DataKey::GovernorCount)
            .unwrap_or(0);
        let id = count + 1;

        // Retrieve WASM hashes from storage
        let governor_wasm: BytesN<32> = env
            .storage()
            .instance()
            .get(&DataKey::GovernorWasm)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::WasmNotFound));
        let timelock_wasm: BytesN<32> = env
            .storage()
            .instance()
            .get(&DataKey::TimelockWasm)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::WasmNotFound));
        let token_votes_wasm: BytesN<32> = env
            .storage()
            .instance()
            .get(&DataKey::TokenVotesWasm)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::WasmNotFound));

        // Generate deterministic salts for each contract based on the ID.
        // This ensures that for a given factory and ID, the addresses are predictable.
        let id_bytes = id.to_be_bytes();
        let mut salt_bin = [0u8; 32];
        salt_bin[0..8].copy_from_slice(&id_bytes);

        // Deploy the dependency contracts.
        //
        // In unit tests we register the contracts directly (instead of deploying external WASM)
        // to avoid VM validation failures when the test environment does not support certain
        // WASM features that may be present in the compiled binaries.
        let (token_votes_addr, timelock_addr, governor_addr) = {
            #[cfg(test)]
            {
                use sorogov_governor::GovernorContract;
                use sorogov_timelock::TimelockContract;
                use sorogov_token_votes::TokenVotesContract;

                salt_bin[31] = 1;
                let token_votes_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deployed_address();
                salt_bin[31] = 2;
                let timelock_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deployed_address();
                salt_bin[31] = 3;
                let governor_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deployed_address();

                env.register_at(&token_votes_addr, TokenVotesContract, ());
                env.register_at(&timelock_addr, TimelockContract, ());
                env.register_at(&governor_addr, GovernorContract, ());

                (token_votes_addr, timelock_addr, governor_addr)
            }

            #[cfg(not(test))]
            {
                // Deploy Token-Votes (salt suffix 1)
                salt_bin[31] = 1;
                let token_votes_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deploy(token_votes_wasm.clone());

                // Deploy Timelock (salt suffix 2)
                salt_bin[31] = 2;
                let timelock_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deploy(timelock_wasm.clone());

                // Deploy Governor (salt suffix 3)
                salt_bin[31] = 3;
                let governor_addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deploy(governor_wasm.clone());

                (token_votes_addr, timelock_addr, governor_addr)
            }
        };

        // 1. Initialize Token-Votes with the underlying token
        TokenVotesClient::new(&env, &token_votes_addr).initialize(&deployer, &token);

        // 2. Initialize Timelock with the Governor address
        TimelockClient::new(&env, &timelock_addr).initialize(
            &deployer,
            &governor_addr,
            &timelock_delay,
            &execution_window,
        );

        // 3. Initialize Governor with Token-Votes and Timelock addresses
        // Convert vote_type u32 to VoteType enum
        let vote_type_enum = match vote_type {
            0 => VoteType::Simple,
            1 => VoteType::Extended,
            2 => VoteType::Quadratic,
            _ => VoteType::Extended, // Default to Extended
        };

        GovernorClient::new(&env, &governor_addr).initialize(
            &deployer,
            &token_votes_addr,
            &timelock_addr,
            &voting_delay,
            &voting_period,
            &quorum_numerator,
            &proposal_threshold,
            &guardian,
            &vote_type_enum,
            &proposal_grace_period,
        );

        // 4. Optionally deploy a treasury governed by the new governor.
        // Deploying a treasury requires both a configured treasury WASM hash
        // (set_treasury_wasm) and an explicit owner list in the deploy args.
        let treasury_addr = if let Some(owners) = treasury_owners {
            let threshold = treasury_threshold.unwrap_or(owners.len());

            salt_bin[31] = 4;
            #[cfg(test)]
            let treasury_addr = {
                use sorogov_treasury::TreasuryContract;
                let addr = env
                    .deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deployed_address();
                env.register_at(&addr, TreasuryContract, ());
                addr
            };
            #[cfg(not(test))]
            let treasury_addr = {
                let wasm = treasury_wasm
                    .unwrap_or_else(|| env.panic_with_error(FactoryError::WasmNotFound));
                env.deployer()
                    .with_current_contract(BytesN::from_array(&env, &salt_bin))
                    .deploy(wasm)
            };

            TreasuryInitClient::new(&env, &treasury_addr).initialize(
                &deployer,
                &owners,
                &threshold,
                &governor_addr,
            );
            Some(treasury_addr)
        } else {
            None
        };

        let entry = GovernorEntry {
            id,
            governor: governor_addr.clone(),
            timelock: timelock_addr.clone(),
            token: token_votes_addr.clone(),
            governor_wasm: governor_wasm.clone(),
            timelock_wasm: timelock_wasm.clone(),
            token_votes_wasm: token_votes_wasm.clone(),
            treasury: treasury_addr.clone(),
            deployer: deployer.clone(),
        };

        let key = DataKey::Governor(id);
        env.storage().persistent().set(&key, &entry);
        env.storage()
            .persistent()
            .extend_ttl(&key, GOVERNOR_TTL_LEDGERS, GOVERNOR_TTL_LEDGERS);
        env.storage().instance().set(&DataKey::GovernorCount, &id);

        emit_governor_deployed(
            &env,
            id,
            &governor_addr,
            &timelock_addr,
            &token_votes_addr,
            &governor_wasm,
            &timelock_wasm,
            &token_votes_wasm,
            &treasury_addr,
            &deployer,
        );

        id
    }

    /// Get a registered governor by ID.
    pub fn get_governor(env: Env, id: u64) -> GovernorEntry {
        let key = DataKey::Governor(id);
        let entry = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| env.panic_with_error(FactoryError::GovernorNotFound));
        env.storage()
            .persistent()
            .extend_ttl(&key, GOVERNOR_TTL_LEDGERS, GOVERNOR_TTL_LEDGERS);
        entry
    }

    /// Get a paginated list of all registered governors.
    pub fn get_all_governors(env: Env, offset: u32, limit: u32) -> Vec<GovernorEntry> {
        let count: u64 = env
            .storage()
            .instance()
            .get(&DataKey::GovernorCount)
            .unwrap_or(0);
        let start = u64::from(offset);
        let end = u64::from(offset.saturating_add(limit)).min(count);
        let mut entries = Vec::new(&env);
        let mut id = start.saturating_add(1);
        while id <= end {
            let entry = Self::get_governor(env.clone(), id);
            entries.push_back(entry);
            id += 1;
        }
        entries
    }

    /// Get total number of deployed governors.
    pub fn governor_count(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::GovernorCount)
            .unwrap_or(0)
    }

    fn require_sufficient_deploy_balance(env: &Env, deployer: &Address) {
        let native_token: Option<Address> = env.storage().instance().get(&DataKey::NativeToken);
        let Some(native_token) = native_token else {
            return;
        };

        let balance = token::TokenClient::new(env, &native_token).balance(deployer);
        if balance < Self::estimate_deploy_cost(env.clone()) {
            env.panic_with_error(FactoryError::InsufficientBalance);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod integration_tests;
