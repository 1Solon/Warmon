-- WarMon user.db schema v2: M6 import audit & diagnostic lookup indices
CREATE INDEX IF NOT EXISTS idx_trades_import_batch
    ON trades (import_batch_id)
    WHERE import_batch_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_trades_source_record
    ON trades (source_record_id)
    WHERE source_record_id IS NOT NULL;
