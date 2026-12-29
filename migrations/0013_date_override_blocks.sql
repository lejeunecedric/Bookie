-- 0013_date_override_blocks.sql — « non disponible » date-range blocks (REQ-A3).
-- One row per covered day, all sharing a generated block_id; deletion removes
-- by block_id so overlapping blocks stay intact. Nullable on purpose: legacy
-- rows (single overrides) keep working — the engine reads kind/date only.

ALTER TABLE date_overrides ADD COLUMN block_id TEXT;

CREATE INDEX IF NOT EXISTS idx_date_overrides_block_id ON date_overrides (block_id);
