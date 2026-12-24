-- WarMon user.db schema v3: remove Run Analysis tables & indices
DROP INDEX IF EXISTS idx_arbi_started;
DROP INDEX IF EXISTS idx_arbi_node;
DROP TABLE IF EXISTS arbi_runs;
DROP INDEX IF EXISTS idx_pt_started;
DROP INDEX IF EXISTS idx_pt_pb;
DROP TABLE IF EXISTS pt_runs;
