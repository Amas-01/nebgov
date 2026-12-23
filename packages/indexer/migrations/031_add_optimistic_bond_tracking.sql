-- Up Migration
-- Add bond outcome tracking to optimistic_proposals (ProposalExpired, BondReleased, BondSlashed)

ALTER TABLE optimistic_proposals
  ADD COLUMN IF NOT EXISTS expired_at_ledger BIGINT,
  ADD COLUMN IF NOT EXISTS bond_released_amount NUMERIC(39, 0),
  ADD COLUMN IF NOT EXISTS bond_released_recipient TEXT,
  ADD COLUMN IF NOT EXISTS bond_slashed_amount NUMERIC(39, 0),
  ADD COLUMN IF NOT EXISTS bond_slashed_recipient TEXT;

-- Down Migration

ALTER TABLE optimistic_proposals
  DROP COLUMN IF EXISTS expired_at_ledger,
  DROP COLUMN IF EXISTS bond_released_amount,
  DROP COLUMN IF EXISTS bond_released_recipient,
  DROP COLUMN IF EXISTS bond_slashed_amount,
  DROP COLUMN IF EXISTS bond_slashed_recipient;
