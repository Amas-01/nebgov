-- Up Migration

-- One row per liquidity pool, keyed by its normalized outcome pair
-- (outcome_a < outcome_b). PoolCreated fills the token pair and
-- PoolInitialized the starting fee; the contract allows the two calls in
-- either order, so each half is nullable until its event arrives. Later fee
-- changes stay in pool_fee_updates.
CREATE TABLE IF NOT EXISTS liquidity_pools (
  outcome_a INTEGER NOT NULL,
  outcome_b INTEGER NOT NULL,
  token_a TEXT,
  token_b TEXT,
  created_ledger INTEGER,
  initial_fee_bps INTEGER,
  initialized_ledger INTEGER,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
  PRIMARY KEY (outcome_a, outcome_b)
);

-- Down Migration

DROP TABLE IF EXISTS liquidity_pools;
