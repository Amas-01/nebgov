use soroban_sdk::{Address, BytesN, Env, Symbol};

pub const GOVERNOR_DEPLOYED_TOPIC: &str = "GovernorDeployed";
pub const WASM_HASHES_UPDATED_TOPIC: &str = "WasmHashesUpdated";
pub const NATIVE_TOKEN_UPDATED_TOPIC: &str = "NativeTokenUpdated";

/// Emitted after a successful `deploy()`, carrying the addresses of every
/// contract spun up for the new governor stack plus the WASM hashes the
/// stack was deployed from, so off-chain indexers can begin tracking it
/// without polling factory storage.
#[derive(Clone)]
#[soroban_sdk::contracttype]
pub struct GovernorDeployedEvent {
    pub id: u64,
    pub governor: Address,
    pub timelock: Address,
    pub token_votes: Address,
    pub governor_wasm: BytesN<32>,
    pub timelock_wasm: BytesN<32>,
    pub token_votes_wasm: BytesN<32>,
    pub treasury: Option<Address>,
    pub deployer: Address,
    pub timestamp: u64,
}

/// Emitted when the admin rotates the WASM hashes used for future `deploy()`
/// calls, so indexers can tell which contract versions new governors run.
#[derive(Clone)]
#[soroban_sdk::contracttype]
pub struct WasmHashesUpdatedEvent {
    pub governor_wasm: BytesN<32>,
    pub timelock_wasm: BytesN<32>,
    pub token_votes_wasm: BytesN<32>,
    pub timestamp: u64,
}

/// Emitted when the admin changes the native token contract used for the
/// deploy-balance preflight check in `deploy()`.
#[derive(Clone)]
#[soroban_sdk::contracttype]
pub struct NativeTokenUpdatedEvent {
    pub token: Address,
    pub timestamp: u64,
}

pub fn emit_governor_deployed(
    env: &Env,
    id: u64,
    governor: &Address,
    timelock: &Address,
    token_votes: &Address,
    governor_wasm: &BytesN<32>,
    timelock_wasm: &BytesN<32>,
    token_votes_wasm: &BytesN<32>,
    treasury: &Option<Address>,
    deployer: &Address,
) {
    env.events().publish(
        (Symbol::new(env, GOVERNOR_DEPLOYED_TOPIC), deployer.clone()),
        GovernorDeployedEvent {
            id,
            governor: governor.clone(),
            timelock: timelock.clone(),
            token_votes: token_votes.clone(),
            governor_wasm: governor_wasm.clone(),
            timelock_wasm: timelock_wasm.clone(),
            token_votes_wasm: token_votes_wasm.clone(),
            treasury: treasury.clone(),
            deployer: deployer.clone(),
            timestamp: env.ledger().timestamp(),
        },
    );
}

pub fn emit_wasm_hashes_updated(
    env: &Env,
    admin: &Address,
    governor_wasm: &BytesN<32>,
    timelock_wasm: &BytesN<32>,
    token_votes_wasm: &BytesN<32>,
) {
    env.events().publish(
        (Symbol::new(env, WASM_HASHES_UPDATED_TOPIC), admin.clone()),
        WasmHashesUpdatedEvent {
            governor_wasm: governor_wasm.clone(),
            timelock_wasm: timelock_wasm.clone(),
            token_votes_wasm: token_votes_wasm.clone(),
            timestamp: env.ledger().timestamp(),
        },
    );
}

pub fn emit_native_token_updated(env: &Env, admin: &Address, token: &Address) {
    env.events().publish(
        (Symbol::new(env, NATIVE_TOKEN_UPDATED_TOPIC), admin.clone()),
        NativeTokenUpdatedEvent {
            token: token.clone(),
            timestamp: env.ledger().timestamp(),
        },
    );
}
