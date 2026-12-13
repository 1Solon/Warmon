-- WarMon user.db initial schema (v1)
-- Irreplaceable single-account user state, history, and locally accrued >90d market/Baro history.

CREATE TABLE IF NOT EXISTS _schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at_ms INTEGER NOT NULL,
    sha256 TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS account_binding (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    account_id TEXT NOT NULL,
    display_name TEXT,
    bound_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS inventory_raw_snapshots (
    slot TEXT PRIMARY KEY CHECK (slot IN ('latest', 'previous')),
    raw_json_zstd BLOB NOT NULL,
    last_inventory_sync_oid TEXT,
    sync_at_ms INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    source TEXT NOT NULL,
    captured_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS inventory_holdings (
    internal_path TEXT NOT NULL,
    item_oid TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT '',
    quantity INTEGER NOT NULL,
    xp INTEGER,
    forma_count INTEGER,
    polarized INTEGER,
    equipped INTEGER NOT NULL DEFAULT 0,
    extra_json TEXT,
    PRIMARY KEY (internal_path, item_oid, category, mod_rank, subtype)
);
CREATE INDEX IF NOT EXISTS idx_holdings_path ON inventory_holdings (internal_path);
CREATE INDEX IF NOT EXISTS idx_holdings_cat ON inventory_holdings (category);

CREATE TABLE IF NOT EXISTS inventory_rivens (
    item_oid TEXT PRIMARY KEY,
    internal_path TEXT NOT NULL,
    compat_path TEXT,
    weapon_slug TEXT,
    polarity TEXT,
    mastery_req INTEGER,
    rerolls INTEGER NOT NULL DEFAULT 0,
    mod_rank INTEGER NOT NULL DEFAULT 0,
    is_veiled INTEGER NOT NULL DEFAULT 0,
    challenge_json TEXT,
    fingerprint_raw TEXT,
    buffs_json TEXT,
    curse_json TEXT,
    seed_u64_text TEXT,
    extra_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_rivens_compat ON inventory_rivens (compat_path);
CREATE INDEX IF NOT EXISTS idx_rivens_weapon ON inventory_rivens (weapon_slug);

CREATE TABLE IF NOT EXISTS inventory_pending_recipes (
    item_oid TEXT PRIMARY KEY,
    internal_path TEXT NOT NULL,
    completion_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS inventory_syndicates (
    syndicate_tag TEXT PRIMARY KEY,
    standing INTEGER NOT NULL,
    title_rank INTEGER NOT NULL,
    daily_cap_remaining INTEGER
);

CREATE TABLE IF NOT EXISTS inventory_mastery_xp (
    internal_path TEXT PRIMARY KEY,
    xp INTEGER NOT NULL,
    mastered INTEGER NOT NULL DEFAULT 0,
    helminth_subsumed INTEGER NOT NULL DEFAULT 0,
    gilded INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS inventory_currencies (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    platinum INTEGER NOT NULL DEFAULT 0,
    regular_credits INTEGER NOT NULL DEFAULT 0,
    endo INTEGER NOT NULL DEFAULT 0,
    ducats INTEGER NOT NULL DEFAULT 0,
    aya INTEGER NOT NULL DEFAULT 0,
    vitus_essence INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS profile_codex_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    account_id TEXT NOT NULL,
    fetched_at_ms INTEGER NOT NULL,
    star_chart_json TEXT,
    intrinsics_json TEXT,
    codex_scans_json TEXT,
    loadouts_json TEXT,
    raw_profile_zstd BLOB
);

CREATE TABLE IF NOT EXISTS import_batches (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    source_filename TEXT NOT NULL,
    imported_at_ms INTEGER NOT NULL,
    inserted_count INTEGER NOT NULL,
    skipped_count INTEGER NOT NULL,
    rolled_back_at_ms INTEGER
);

CREATE TABLE IF NOT EXISTS trades (
    id TEXT PRIMARY KEY,
    occurred_at_ms INTEGER NOT NULL,
    trade_type TEXT NOT NULL,
    partner_name TEXT,
    plat_gained INTEGER NOT NULL DEFAULT 0,
    plat_spent INTEGER NOT NULL DEFAULT 0,
    credits_tax INTEGER,
    source TEXT NOT NULL,
    source_record_id TEXT UNIQUE,
    import_batch_id TEXT REFERENCES import_batches(id),
    log_stamp TEXT,
    notes TEXT,
    edited_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_trades_time ON trades (occurred_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_trades_partner ON trades (partner_name, occurred_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_trades_type ON trades (trade_type, occurred_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_trades_batch ON trades (import_batch_id);

CREATE TABLE IF NOT EXISTS trade_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    trade_id TEXT NOT NULL REFERENCES trades(id) ON DELETE CASCADE,
    direction TEXT NOT NULL,
    internal_path TEXT,
    market_slug TEXT,
    item_name TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_trade_items_trade ON trade_items (trade_id);
CREATE INDEX IF NOT EXISTS idx_trade_items_slug ON trade_items (market_slug);
CREATE INDEX IF NOT EXISTS idx_trade_items_path ON trade_items (internal_path);

CREATE TABLE IF NOT EXISTS trade_order_matches (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    trade_id TEXT NOT NULL REFERENCES trades(id) ON DELETE CASCADE,
    match_stage TEXT NOT NULL,
    wfm_order_id TEXT,
    wfm_contract_id TEXT,
    matched_slug TEXT,
    closed_qty INTEGER,
    status TEXT NOT NULL,
    matched_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_trade_matches_trade ON trade_order_matches (trade_id);
CREATE INDEX IF NOT EXISTS idx_trade_matches_order ON trade_order_matches (wfm_order_id);

CREATE TABLE IF NOT EXISTS wfm_price_history_daily (
    market_slug TEXT NOT NULL,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT '',
    day_utc TEXT NOT NULL,
    volume INTEGER NOT NULL,
    min_price REAL,
    max_price REAL,
    open_price REAL,
    closed_price REAL,
    avg_price REAL,
    wa_price REAL,
    median REAL,
    donch_top REAL,
    donch_bot REAL,
    PRIMARY KEY (market_slug, mod_rank, subtype, day_utc)
);

CREATE TABLE IF NOT EXISTS baro_visits (
    visit_id TEXT PRIMARY KEY,
    arrived_at_ms INTEGER NOT NULL,
    departed_at_ms INTEGER,
    relay_location TEXT,
    source TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS baro_visit_items (
    visit_id TEXT NOT NULL REFERENCES baro_visits(visit_id) ON DELETE CASCADE,
    internal_path TEXT NOT NULL,
    item_name TEXT NOT NULL,
    ducats INTEGER,
    credits INTEGER,
    PRIMARY KEY (visit_id, internal_path)
);

CREATE TABLE IF NOT EXISTS daily_wealth_snapshots (
    day_local TEXT PRIMARY KEY,
    captured_at_ms INTEGER NOT NULL,
    platinum INTEGER,
    credits INTEGER,
    endo INTEGER,
    ducats INTEGER,
    aya INTEGER,
    vitus INTEGER,
    inventory_value_plat INTEGER,
    mastery_xp INTEGER,
    relics_opened INTEGER,
    trades_count INTEGER,
    extra_resources_json TEXT,
    import_batch_id TEXT REFERENCES import_batches(id)
);
CREATE INDEX IF NOT EXISTS idx_wealth_batch ON daily_wealth_snapshots (import_batch_id);

CREATE TABLE IF NOT EXISTS mission_runs (
    id TEXT PRIMARY KEY,
    ended_at_ms INTEGER NOT NULL,
    mission_type TEXT,
    location TEXT,
    end_reason TEXT,
    credits_gained INTEGER NOT NULL DEFAULT 0,
    endo_gained INTEGER NOT NULL DEFAULT 0,
    est_plat REAL,
    est_ducats INTEGER,
    sync_oid TEXT,
    is_approximate INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_mission_runs_time ON mission_runs (ended_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_mission_runs_type ON mission_runs (mission_type, ended_at_ms DESC);

CREATE TABLE IF NOT EXISTS mission_run_items (
    run_id TEXT NOT NULL REFERENCES mission_runs(id) ON DELETE CASCADE,
    internal_path TEXT NOT NULL,
    item_name TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    est_plat_unit REAL,
    est_ducats_unit INTEGER,
    PRIMARY KEY (run_id, internal_path)
);
CREATE INDEX IF NOT EXISTS idx_mission_items_path ON mission_run_items (internal_path);

CREATE TABLE IF NOT EXISTS arbi_runs (
    id TEXT PRIMARY KEY,
    started_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER,
    node_id TEXT NOT NULL,
    mission_type TEXT NOT NULL,
    waves_per_rotation INTEGER NOT NULL,
    active_duration_ms INTEGER NOT NULL,
    rotations INTEGER NOT NULL,
    drones_killed INTEGER NOT NULL,
    valid_enemies_killed INTEGER NOT NULL,
    avg_drone_interval_ms REAL,
    expected_vitus_mean REAL,
    expected_vitus_std REAL,
    luck_percentile REAL,
    actual_vitus INTEGER,
    quantiles_json TEXT,
    squad_json TEXT,
    saturation_bins_json TEXT,
    spawn_coords_json TEXT,
    end_reason TEXT NOT NULL,
    source TEXT NOT NULL,
    raw_log_relpath TEXT,
    tags_json TEXT,
    notes TEXT
);
CREATE INDEX IF NOT EXISTS idx_arbi_started ON arbi_runs (started_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_arbi_node ON arbi_runs (node_id, started_at_ms DESC);

CREATE TABLE IF NOT EXISTS pt_runs (
    id TEXT PRIMARY KEY,
    started_at_ms INTEGER NOT NULL,
    ended_at_ms INTEGER,
    flight_ms INTEGER,
    flight_unreliable INTEGER NOT NULL DEFAULT 0,
    total_ms INTEGER NOT NULL,
    complete INTEGER NOT NULL DEFAULT 0,
    bugged INTEGER NOT NULL DEFAULT 0,
    host_migration INTEGER NOT NULL DEFAULT 0,
    end_reason TEXT NOT NULL,
    source TEXT NOT NULL,
    squad_json TEXT,
    phases_json TEXT NOT NULL,
    raw_log_relpath TEXT,
    tags_json TEXT,
    notes TEXT
);
CREATE INDEX IF NOT EXISTS idx_pt_started ON pt_runs (started_at_ms DESC);
CREATE INDEX IF NOT EXISTS idx_pt_pb ON pt_runs (complete, total_ms ASC);

CREATE TABLE IF NOT EXISTS safety_rules_config (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    rules_json TEXT NOT NULL,
    default_spare INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS safety_item_overrides (
    internal_path TEXT PRIMARY KEY,
    locked INTEGER NOT NULL DEFAULT 0,
    spare_override INTEGER,
    set_keep_override INTEGER
);

CREATE TABLE IF NOT EXISTS user_pins (
    kind TEXT NOT NULL,
    target_key TEXT NOT NULL,
    payload_json TEXT,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (kind, target_key)
);

CREATE TABLE IF NOT EXISTS market_alert_rules (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    config_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS market_alert_seen (
    rule_id TEXT NOT NULL,
    seen_key TEXT NOT NULL,
    seen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (rule_id, seen_key)
);

CREATE TABLE IF NOT EXISTS market_alert_hits (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_id TEXT NOT NULL,
    triggered_at_ms INTEGER NOT NULL,
    summary TEXT NOT NULL,
    payload_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_alert_hits_time ON market_alert_hits (triggered_at_ms DESC);

CREATE TABLE IF NOT EXISTS notification_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    source TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT,
    payload_json TEXT,
    created_at_ms INTEGER NOT NULL,
    read INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_notif_log_time ON notification_log (created_at_ms DESC);

CREATE TABLE IF NOT EXISTS bulk_sell_batches (
    id TEXT PRIMARY KEY,
    created_at_ms INTEGER NOT NULL,
    status TEXT NOT NULL,
    summary_json TEXT
);

CREATE TABLE IF NOT EXISTS bulk_sell_intents (
    id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES bulk_sell_batches(id) ON DELETE CASCADE,
    market_slug TEXT NOT NULL,
    wfm_item_id TEXT NOT NULL,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT '',
    action TEXT NOT NULL,
    existing_order_id TEXT,
    target_platinum INTEGER NOT NULL,
    target_quantity INTEGER NOT NULL,
    per_trade INTEGER,
    visible INTEGER NOT NULL DEFAULT 1,
    state TEXT NOT NULL CHECK (state IN ('pending', 'in_flight', 'succeeded', 'failed', 'reconciled')),
    wfm_order_id TEXT,
    error_text TEXT,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bulk_intents_batch_state ON bulk_sell_intents (batch_id, state);
