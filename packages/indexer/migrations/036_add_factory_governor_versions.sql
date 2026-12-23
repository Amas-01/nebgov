-- Up Migration

-- Record which WASM hashes each factory governor was deployed from, plus the
-- optional treasury address, so clients can tell which contract version a
-- DAO is running.
ALTER TABLE factory_governors
  ADD COLUMN IF NOT EXISTS governor_wasm TEXT,
  ADD COLUMN IF NOT EXISTS timelock_wasm TEXT,
  ADD COLUMN IF NOT EXISTS token_votes_wasm TEXT,
  ADD COLUMN IF NOT EXISTS treasury TEXT;

-- Latest WASM hashes / native token configured on the governor factory,
-- updated by WasmHashesUpdated and NativeTokenUpdated events.
CREATE TABLE IF NOT EXISTS factory_wasm_hashes (
  id SMALLINT PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  governor_wasm TEXT,
  timelock_wasm TEXT,
  token_votes_wasm TEXT,
  native_token TEXT,
  updated_ledger BIGINT NOT NULL,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- Down Migration

ALTER TABLE factory_governors
  DROP COLUMN IF EXISTS governor_wasm,
  DROP COLUMN IF EXISTS timelock_wasm,
  DROP COLUMN IF EXISTS token_votes_wasm,
  DROP COLUMN IF EXISTS treasury;

DROP TABLE IF EXISTS factory_wasm_hashes;
