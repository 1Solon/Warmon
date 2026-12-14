-- WarMon cache.db schema (versioned wipe-and-rebuild; zero cache migrations)

CREATE TABLE IF NOT EXISTS upstream_sync_meta (
    source_key TEXT PRIMARY KEY,
    etag TEXT,
    version_hash TEXT,
    last_fetched_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER
);

CREATE TABLE IF NOT EXISTS cached_blobs (
    cache_key TEXT PRIMARY KEY,
    payload_zstd BLOB NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS catalog_items (
    internal_path TEXT PRIMARY KEY,
    category TEXT NOT NULL,
    name_en TEXT NOT NULL,
    localized_names_json TEXT,
    mastery_req INTEGER,
    tradable INTEGER NOT NULL DEFAULT 0,
    vaulted INTEGER NOT NULL DEFAULT 0,
    ducats INTEGER,
    max_rank INTEGER,
    texture_path TEXT,
    extra_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_catalog_items_cat ON catalog_items (category);
CREATE INDEX IF NOT EXISTS idx_catalog_items_name ON catalog_items (name_en COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS catalog_recipes (
    recipe_path TEXT PRIMARY KEY,
    result_path TEXT NOT NULL,
    result_count INTEGER NOT NULL DEFAULT 1,
    build_time_sec INTEGER,
    build_price INTEGER,
    extra_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_catalog_recipes_result ON catalog_recipes (result_path);

CREATE TABLE IF NOT EXISTS catalog_recipe_ingredients (
    recipe_path TEXT NOT NULL REFERENCES catalog_recipes(recipe_path) ON DELETE CASCADE,
    ingredient_path TEXT NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (recipe_path, ingredient_path)
);
CREATE INDEX IF NOT EXISTS idx_recipe_ing_path ON catalog_recipe_ingredients (ingredient_path);

CREATE TABLE IF NOT EXISTS catalog_relics (
    relic_path TEXT PRIMARY KEY,
    tier TEXT NOT NULL,
    code TEXT NOT NULL,
    name_en TEXT NOT NULL,
    market_slug TEXT,
    vaulted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS catalog_relic_rewards (
    relic_path TEXT NOT NULL REFERENCES catalog_relics(relic_path) ON DELETE CASCADE,
    reward_name TEXT NOT NULL,
    reward_internal_path TEXT,
    reward_market_slug TEXT,
    rarity TEXT NOT NULL,
    chance_intact REAL NOT NULL,
    ducats INTEGER,
    PRIMARY KEY (relic_path, reward_name)
);
CREATE INDEX IF NOT EXISTS idx_relic_rewards_slug ON catalog_relic_rewards (reward_market_slug);
CREATE INDEX IF NOT EXISTS idx_relic_rewards_path ON catalog_relic_rewards (reward_internal_path);

CREATE TABLE IF NOT EXISTS catalog_drops (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    item_name TEXT NOT NULL,
    internal_path TEXT,
    source_kind TEXT NOT NULL,
    location TEXT NOT NULL,
    rotation TEXT,
    rarity TEXT,
    chance REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_drops_path ON catalog_drops (internal_path);
CREATE INDEX IF NOT EXISTS idx_drops_item ON catalog_drops (item_name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_drops_location ON catalog_drops (location);

CREATE TABLE IF NOT EXISTS catalog_riven_weapons (
    slug TEXT PRIMARY KEY,
    internal_path TEXT,
    weapon_group TEXT,
    riven_type TEXT,
    disposition REAL,
    extra_json TEXT
);

CREATE TABLE IF NOT EXISTS catalog_riven_attributes (
    url_name TEXT PRIMARY KEY,
    effect TEXT NOT NULL,
    positive_only INTEGER NOT NULL DEFAULT 0,
    negative_only INTEGER NOT NULL DEFAULT 0,
    exclusive_to_json TEXT,
    extra_json TEXT
);

CREATE TABLE IF NOT EXISTS catalog_riven_good_rolls (
    weapon_key TEXT PRIMARY KEY,
    mandatory_json TEXT NOT NULL,
    optional_json TEXT NOT NULL,
    accepted_bad_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS arbi_schedule (
    epoch_sec INTEGER PRIMARY KEY,
    node_id TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_arbi_sched_node ON arbi_schedule (node_id, epoch_sec);

CREATE TABLE IF NOT EXISTS wfm_items (
    item_id TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    internal_path TEXT,
    tags_json TEXT,
    ducats INTEGER,
    trading_tax INTEGER,
    tradable INTEGER NOT NULL DEFAULT 1,
    set_root INTEGER NOT NULL DEFAULT 0,
    max_rank INTEGER,
    subtypes_json TEXT,
    detail_hydrated_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_wfm_items_path ON wfm_items (internal_path);

CREATE TABLE IF NOT EXISTS wfm_item_sets (
    set_slug TEXT NOT NULL,
    part_slug TEXT NOT NULL,
    quantity_in_set INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (set_slug, part_slug)
);
CREATE INDEX IF NOT EXISTS idx_wfm_sets_part ON wfm_item_sets (part_slug);

CREATE TABLE IF NOT EXISTS wfm_price_snapshots (
    market_slug TEXT NOT NULL,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT '',
    top_sell_json TEXT,
    top_buy_json TEXT,
    live_min_sell INTEGER,
    live_max_buy INTEGER,
    wa_price_48h REAL,
    median_48h REAL,
    volume_48h INTEGER,
    hydrated_at_ms INTEGER NOT NULL,
    priority_tier INTEGER NOT NULL DEFAULT 2,
    PRIMARY KEY (market_slug, mod_rank, subtype)
);
CREATE INDEX IF NOT EXISTS idx_wfm_snap_age ON wfm_price_snapshots (hydrated_at_ms ASC);
CREATE INDEX IF NOT EXISTS idx_wfm_snap_prio ON wfm_price_snapshots (priority_tier, hydrated_at_ms ASC);

CREATE TABLE IF NOT EXISTS wfm_my_orders (
    order_id TEXT PRIMARY KEY,
    item_id TEXT NOT NULL,
    market_slug TEXT NOT NULL,
    order_type TEXT NOT NULL,
    platinum INTEGER NOT NULL,
    quantity INTEGER NOT NULL,
    per_trade INTEGER,
    mod_rank INTEGER NOT NULL DEFAULT -1,
    subtype TEXT NOT NULL DEFAULT '',
    amber_stars INTEGER,
    cyan_stars INTEGER,
    visible INTEGER NOT NULL DEFAULT 1,
    synced_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_wfm_my_orders_slug ON wfm_my_orders (market_slug, order_type);

CREATE TABLE IF NOT EXISTS wfm_my_riven_contracts (
    contract_id TEXT PRIMARY KEY,
    weapon_slug TEXT NOT NULL,
    riven_name TEXT NOT NULL,
    buyout_price INTEGER,
    starting_price INTEGER,
    top_bid INTEGER,
    is_direct_sell INTEGER NOT NULL DEFAULT 0,
    visible INTEGER NOT NULL DEFAULT 1,
    closed INTEGER NOT NULL DEFAULT 0,
    payload_json TEXT NOT NULL,
    synced_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS icon_cache_index (
    source_key TEXT PRIMARY KEY,
    sha256 TEXT NOT NULL,
    ext TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    last_accessed_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_icon_cache_lru ON icon_cache_index (last_accessed_at_ms ASC);

CREATE VIRTUAL TABLE IF NOT EXISTS catalog_search_fts USING fts5(
    internal_path UNINDEXED,
    name_en,
    localized_names,
    market_slug,
    category,
    tags,
    tokenize='unicode61',
    prefix='2 3'
);

CREATE VIRTUAL TABLE IF NOT EXISTS drops_search_fts USING fts5(
    drop_id UNINDEXED,
    item_name,
    location,
    source_kind,
    tokenize='unicode61',
    prefix='2 3'
);
