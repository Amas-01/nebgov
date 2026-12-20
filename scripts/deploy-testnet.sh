import { CID } from 'multiformats/cid'
import { sha256 } from 'multiformats/hashes/sha2'
import { equals } from 'multiformats/bytes'
import * as raw from 'multiformats/codecs/raw'
import * as dagPb from '@ipld/dag-pb'
import { CarBlockIterator } from '@ipld/car'

export type VerifyFailure =
  | 'hash_mismatch'      // content does not hash to its CID: CORRUPTION / SUBSTITUTION
  | 'invalid_car'        // root not in CAR or CAR unparsable
  | 'missing_blocks'     // DAG links point to blocks not returned
  | 'unsupported_codec'
  | 'unsupported_hash'
  | 'too_large'
  | 'fetch_failed'       // network/HTTP problem: NOT evidence of corruption

export type VerifyResult =
  | { ok: true; blocks: number; bytes: number }
  | { ok: false; reason: VerifyFailure; detail: string }

class VerifyError extends Error {
  constructor(public reason: VerifyFailure, detail: string) { super(detail) }
}

const HASHERS: Record<number, { digest(b: Uint8Array): Promise<{ digest: Uint8Array }> | { digest: Uint8Array } }> = {
  [sha256.code]: sha256,
}

async function verifyBlock(cid: CID, bytes: Uint8Array): Promise<void> {
  if (cid.multihash.code === 0x00) { // identity CID: bytes are the CID itself
    if (!equals(cid.multihash.digest, bytes)) throw new VerifyError('hash_mismatch', `identity ${cid}`)
    return
  }
  const hasher = HASHERS[cid.multihash.code]
  if (!hasher) throw new VerifyError('unsupported_hash', `multihash 0x${cid.multihash.code.toString(16)} for ${cid}`)
  const { digest } = await hasher.digest(bytes)
  if (!equals(digest, cid.multihash.digest)) {
    throw new VerifyError('hash_mismatch', `block ${cid} content does not match its CID`)
  }
}

function linksOf(cid: CID, bytes: Uint8Array): CID[] {
  if (cid.code === raw.code) return []
  if (cid.code === dagPb.code) return dagPb.decode(bytes).Links.map((l) => l.Hash)
  throw new VerifyError('unsupported_codec', `codec 0x${cid.code.toString(16)} for ${cid}`)
}

# ====================================================================
# Deploy contracts in dependency order
# ====================================================================

# 1. Token-Votes
deploy_contract "$WASM_DIR/sorogov_token_votes.wasm" "TOKEN_VOTES_ADDRESS"

# 2. Timelock (needs governor address — use a placeholder, then update)
deploy_contract "$WASM_DIR/sorogov_timelock.wasm" "TIMELOCK_ADDRESS"

# 3. Governor
deploy_contract "$WASM_DIR/sorogov_governor.wasm" "GOVERNOR_ADDRESS"

# 4. Treasury
deploy_contract "$WASM_DIR/sorogov_treasury.wasm" "TREASURY_ADDRESS"

# 5. Factory
deploy_contract "$WASM_DIR/sorogov_governor_factory.wasm" "FACTORY_ADDRESS"

# 6. Liquidity
deploy_contract "$WASM_DIR/sorogov_liquidity.wasm" "LIQUIDITY_ADDRESS"

# 7. Signal-Anchor
deploy_contract "$WASM_DIR/sorogov_signal_anchor.wasm" "SIGNAL_ANCHOR_CONTRACT_ID"

# 8. Guardian-Council (special: deploy with constructor arg)
if [[ -z "${GUARDIAN_COUNCIL_ADDRESS:-}" ]]; then
  info "Deploying guardian-council with deployer constructor ..."
  local guardian_council_addr
  guardian_council_addr="$(stellar contract deploy \
    --wasm "$WASM_DIR/sorogov_guardian_council.wasm" \
    --source "$IDENTITY" \
    --network "$NETWORK" \
    -- --deployer "$DEPLOYER_ADDR")"
  [[ -n "$guardian_council_addr" ]] || fail "Deploy returned empty address for guardian-council"
  persist "GUARDIAN_COUNCIL_ADDRESS" "$guardian_council_addr"
  ok "GUARDIAN_COUNCIL_ADDRESS = $guardian_council_addr"
else
  warn "GUARDIAN_COUNCIL_ADDRESS already set ($GUARDIAN_COUNCIL_ADDRESS) — skipping deploy"
fi

# 9. Treasury-Streams
deploy_contract "$WASM_DIR/sorogov_treasury_streams.wasm" "TREASURY_STREAMS_ADDRESS"

# 10. Voting-Rewards (initialized below, after the governor, with the governor as admin)
deploy_contract "$WASM_DIR/sorogov_voting_rewards.wasm" "VOTING_REWARDS_ADDRESS"

# ====================================================================
# Initialize contracts (idempotent — each checks storage internally)
# ====================================================================

# Resolve token addresses. If no governance token is provided, use native XLM.
NATIVE_TOKEN="${NATIVE_TOKEN_ADDRESS:-CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC}"
SEP41_TOKEN="${SEP41_TOKEN_ADDRESS:-$NATIVE_TOKEN}"

# -- Initialize token-votes ------------------------------------------
info "Initializing token-votes ..."
stellar contract invoke \
  --id "$TOKEN_VOTES_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --token "$SEP41_TOKEN" \
  2>/dev/null && ok "token-votes initialized" \
  || warn "token-votes already initialized (or init failed — check manually)"

# -- Initialize timelock (use governor address or deployer as placeholder) -
TIMELOCK_GOVERNOR="${GOVERNOR_ADDRESS:-$DEPLOYER_ADDR}"
TIMELOCK_DELAY="${TIMELOCK_MIN_DELAY:-3600}"
TIMELOCK_WINDOW="${TIMELOCK_EXECUTION_WINDOW:-86400}"

info "Initializing timelock ..."
stellar contract invoke \
  --id "$TIMELOCK_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --governor "$TIMELOCK_GOVERNOR" \
  --min_delay "$TIMELOCK_DELAY" \
  --execution_window "$TIMELOCK_WINDOW" \
  2>/dev/null && ok "timelock initialized" \
  || warn "timelock already initialized (or init failed — check manually)"

# Persist timelock parameters
persist "TIMELOCK_MIN_DELAY" "$TIMELOCK_DELAY"
persist "TIMELOCK_EXECUTION_WINDOW" "$TIMELOCK_WINDOW"

# -- Initialize governor ----------------------------------------------
DELAY="${VOTING_DELAY:-60}"
PERIOD="${VOTING_PERIOD:-17280}"
QUORUM="${QUORUM_NUMERATOR:-4}"
THRESHOLD="${PROPOSAL_THRESHOLD:-100000000}"
PROPOSAL_GRACE="${PROPOSAL_GRACE_PERIOD:-120960}"
GUARDIAN="${GUARDIAN_ADDRESS:-$DEPLOYER_ADDR}"
VOTE_TYPE="${VOTE_TYPE:-Extended}"

info "Initializing governor ..."
stellar contract invoke \
  --id "$GOVERNOR_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --votes_token "$TOKEN_VOTES_ADDRESS" \
  --timelock "$TIMELOCK_ADDRESS" \
  --voting_delay "$DELAY" \
  --voting_period "$PERIOD" \
  --quorum_numerator "$QUORUM" \
  --proposal_threshold "$THRESHOLD" \
  --proposal_grace_period "$PROPOSAL_GRACE" \
  --guardian "$GUARDIAN" \
  --vote_type "$VOTE_TYPE" \
  2>/dev/null && ok "governor initialized" \
  || warn "governor already initialized (or init failed — check manually)"

# Persist proposal grace period
persist "PROPOSAL_GRACE_PERIOD" "$PROPOSAL_GRACE"

# -- Initialize treasury -----------------------------------------------
TREASURY_THRESH="${TREASURY_THRESHOLD:-1}"

info "Initializing treasury ..."
stellar contract invoke \
  --id "$TREASURY_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --owners "[\"$DEPLOYER_ADDR\"]" \
  --threshold "$TREASURY_THRESH" \
  --governor "$GOVERNOR_ADDRESS" \
  2>/dev/null && ok "treasury initialized" \
  || warn "treasury already initialized (or init failed — check manually)"

# -- Initialize factory ------------------------------------------------
info "Initializing factory ..."

# Install each WASM and capture its hash for the factory.
GOVERNOR_HASH="$(stellar contract install \
  --wasm "$WASM_DIR/sorogov_governor.wasm" \
  --source "$IDENTITY" \
  --network "$NETWORK")"

TIMELOCK_HASH="$(stellar contract install \
  --wasm "$WASM_DIR/sorogov_timelock.wasm" \
  --source "$IDENTITY" \
  --network "$NETWORK")"

TOKEN_VOTES_HASH="$(stellar contract install \
  --wasm "$WASM_DIR/sorogov_token_votes.wasm" \
  --source "$IDENTITY" \
  --network "$NETWORK")"

stellar contract invoke \
  --id "$FACTORY_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --governor_wasm "$GOVERNOR_HASH" \
  --timelock_wasm "$TIMELOCK_HASH" \
  --token_votes_wasm "$TOKEN_VOTES_HASH" \
  2>/dev/null && ok "factory initialized" \
  || warn "factory already initialized (or init failed — check manually)"

info "Configuring factory native token preflight ..."
stellar contract invoke \
  --id "$FACTORY_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- set_native_token \
  --admin "$DEPLOYER_ADDR" \
  --native_token "$NATIVE_TOKEN" \
  2>/dev/null && ok "factory native token configured" \
  || warn "factory native token already configured (or update failed — check manually)"

info "Configuring factory treasury WASM ..."
TREASURY_HASH="$(stellar contract install \
  --wasm "$WASM_DIR/sorogov_treasury.wasm" \
  --source "$IDENTITY" \
  --network "$NETWORK")"

stellar contract invoke \
  --id "$FACTORY_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- set_treasury_wasm \
  --admin "$DEPLOYER_ADDR" \
  --treasury_wasm "$TREASURY_HASH" \
  2>/dev/null && ok "factory treasury wasm configured" \
  || warn "factory treasury wasm already configured (or update failed — check manually)"

# -- Initialize signal-anchor -----------------------------------------
info "Initializing signal-anchor ..."
stellar contract invoke \
  --id "$SIGNAL_ANCHOR_CONTRACT_ID" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  2>/dev/null && ok "signal-anchor initialized" \
  || warn "signal-anchor already initialized (or init failed — check manually)"

# -- Initialize voting-rewards ----------------------------------------
# The admin must end up as the governor's address so that publishing an epoch
# root is a governance-executed action. initialize() calls admin.require_auth(),
# which a contract address cannot satisfy from a CLI invocation, so initialize
# with the deployer and then hand the admin role to the governor via set_admin.
# This step therefore runs after the governor has been deployed.
VOTING_REWARDS_EPOCH_DURATION="${VOTING_REWARDS_EPOCH_DURATION:-17280}"
VOTING_REWARDS_TOKEN="${VOTING_REWARDS_TOKEN:-$SEP41_TOKEN}"

info "Initializing voting-rewards ..."
stellar contract invoke \
  --id "$VOTING_REWARDS_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  --reward_token "$VOTING_REWARDS_TOKEN" \
  --epoch_duration_ledgers "$VOTING_REWARDS_EPOCH_DURATION" \
  2>/dev/null && ok "voting-rewards initialized" \
  || warn "voting-rewards already initialized (or init failed — check manually)"

info "Proposing voting-rewards admin transfer to governor ..."
stellar contract invoke \
  --id "$VOTING_REWARDS_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- propose_admin \
  --admin "$DEPLOYER_ADDR" \
  --new_admin "$GOVERNOR_ADDRESS" \
  2>/dev/null && ok "voting-rewards admin transfer proposed — requires governance proposal to call accept_admin" \
  || warn "voting-rewards admin transfer already proposed or failed — run verify-deployment.sh"

# Persist voting-rewards parameters
persist "VOTING_REWARDS_EPOCH_DURATION" "$VOTING_REWARDS_EPOCH_DURATION"
persist "VOTING_REWARDS_TOKEN" "$VOTING_REWARDS_TOKEN"

# -- Initialize guardian-council ----------------------------------------
info "Initializing guardian-council ..."
stellar contract invoke \
  --id "$GUARDIAN_COUNCIL_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$DEPLOYER_ADDR" \
  2>/dev/null && ok "guardian-council initialized" \
  || warn "guardian-council already initialized (or init failed — check manually)"

# -- Initialize treasury-streams ----------------------------------------
info "Initializing treasury-streams ..."
stellar contract invoke \
  --id "$TREASURY_STREAMS_ADDRESS" \
  --source "$IDENTITY" \
  --network "$NETWORK" \
  -- initialize \
  --admin "$TREASURY_ADDRESS" \
  --governor "$GOVERNOR_ADDRESS" \
  2>/dev/null && ok "treasury-streams initialized" \
  || warn "treasury-streams already initialized (or init failed — check manually)"

export async function verifyPinnedCid(
  cidStr: string,
  opts: { gatewayUrl: string; timeoutMs?: number; maxBytes?: number; fetchImpl?: typeof fetch },
): Promise<VerifyResult> {
  const f = opts.fetchImpl ?? fetch
  let cid: CID
  try { cid = CID.parse(cidStr) } catch (e) {
    return { ok: false, reason: 'invalid_car', detail: `bad CID ${cidStr}` }
  }
  try {
    const res = await f(`${opts.gatewayUrl.replace(/\/$/, '')}/ipfs/${cid}?format=car&dag-scope=all`, {
      headers: { Accept: 'application/vnd.ipld.car' },
      signal: AbortSignal.timeout(opts.timeoutMs ?? 30_000),
    })
    if (!res.ok || !res.body) return { ok: false, reason: 'fetch_failed', detail: `HTTP ${res.status}` }
    return await verifyCarStream(cid, res.body as unknown as AsyncIterable<Uint8Array>, { maxBytes: opts.maxBytes })
  } catch (e) {
    return { ok: false, reason: 'fetch_failed', detail: String(e) }
  }
}
