# Core Domain Model & Embedded SQLite Schema

Canonical ubiquitous language is published in root [GLOSSARY.md](../../GLOSSARY.md), and the storage architecture rationale is recorded in [ADR-0003: Dual-SQLite Storage (`user.db` + `cache.db`) and Four-Way Persistence Boundary](../adr/0003-dual-sqlite-storage-and-persistence-boundary.md).

## 1. Canonical Ubiquitous Language (`GLOSSARY.md`)

- Single root [GLOSSARY.md](../../GLOSSARY.md) (pure domain vocabulary, zero implementation details) organized into seven clusters: **Catalog & Game Data**, **Inventory & Progression**, **Trading & Market**, **Rivens**, **Runs & Telemetry**, **Overlays & Alerts**, and **Imports, Exports & Privacy**.
- Key canonical terms and banned synonyms:
  - **Catalog Item** (keyed by normalized **Internal Path**, stripping `/Lotus/StoreItems/` → `/Lotus/`; _avoid_ `uniqueName`/`gameRef`/`ItemType`), **Drop Source**, **Relic**, **Ducatonator**, **World State**.
  - **Inventory**, **Inventory Holding**, **Inventory Baseline**, **Personal Profile**, **Codex**, **Mastery Plan**, **Foundry Chain**.
  - **Market Item** (keyed by lowercase **Market Slug**), **Market Variant** (`(Market Slug, Rank, Subtype)`), **Market Order**, **Price Snapshot**, **Price History**, **Market Pulse**, **Presence Hold**, **Trade**, **Trade Ledger**, **Cost Lot**, **Order Match**, **Safe-to-Sell**, **Safety Reservation**, **Saved Selection**, **Bulk Sell Batch**, **Order Intent**, **Market Alert**, **Daily Wealth Snapshot**.
  - **Riven**, **Riven Fingerprint**, **Riven Grade**, **Roll Tier**, **Riven Contract** (_avoid_ riven auction).
  - **Telemetry Event**, **Mission Run**, **Arbitration Run**, **Vitus Luck**, **Profit-Taker Run**.
  - **Overlay**, **Overlay Role**, **Overlay Anchor**, **Interactive Unlock**, **Companion HUD**, **Overlay Health**, **Notification Source**, **Quiet Hours**, **Notification History**, **Webhook Target**, **Workspace**.
  - **Import Batch**, **Diagnostic Bundle**, **User Backup**.

## 2. Four-Way Persistence Boundary & On-Disk Layout

1. **OS Keyring (`SecretStore`)**: `warframe.market` session JWT/cookie (`wfm.session`, rotated immediately on every 2xx `Authorization` header) and notification webhook URLs (`webhook.<id>.url`). Never written in plaintext to TOML or SQLite. (Per [ADR-0002](../adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md), DE's session `nonce` is strictly RAM-only and never persisted anywhere.)
2. **Plain Files (TOML & Immutable Blobs)**:
   - `config.toml` — preferences, hotkeys, notification channel routing, window geometry, onboarding state.
   - `overlay.toml` — per-role overlay enable, normalized `Overlay Anchor`s, opacity, density, scale, field visibility, and section order.
   - `workspaces.toml` — implicit `Default` + up to 20 named **Workspaces** (sidebar layout, view layout plans, filter bars, popout bounds/pins).
   - `themes/*.toml` — sparse user theme overrides extending built-in presets.
   - `sounds/*` — imported custom alert audio files (`<= 5 MiB`).
   - `cache/icons/<sha256>.<ext>` — content-addressed icon cache (`256 MiB` LRU).
   - `logs/runs/arbi/<run_id>.log.gz` and `logs/runs/pt/<run_id>.log.gz` (+ `.partial.log` mid-run crash salvage) — raw `EE.log` run slices kept off SQLite B-trees and referenced via relative path.
   - `debug/ocr/` — opt-in ROI-only OCR debug ring buffer (20 captures max, auto-purged when disabled).
3. **SQLite `user.db` (Irreplaceable Single-Account State & Accrued History)**:
   - Single active Warframe account per data directory (alt accounts use `--data-dir`), with recorded `account_id` binding and a confirmation guard on account mismatch.
   - Holds inventory baseline & normalized holdings, Personal Profile / Codex scans, unbounded Trade Ledger, `import_batches`, locally accrued `>90d` `wfm_price_history_daily`, `baro_visits` / `baro_visit_items`, daily wealth snapshots, mission/Arbi/PT runs, Safe-to-Sell rules/overrides, pins/goals/saved selections, market alerts, notification log, and Bulk Sell Workbench crash-recovery journal.
4. **SQLite `cache.db` (100% Wipeable Upstream Caches & Search Indexes)**:
   - Holds DE Public Export catalogs/recipes/relics, WFCD drop tables, riven catalogs & 44bananas good rolls, `browse.wf` Arbitration schedule, WFM item/set catalogs, ephemeral **Price Snapshots**, synced active WFM orders/contracts, icon cache index, `upstream_sync_meta`, and `FTS5` search tables.

## 3. SQLite Engine Pragmas, Concurrency & Migration Strategy

- **Engine**: Embedded `rusqlite` (bundled SQLite with `FTS5`) inside `crates/warmon-storage`.
- **Pragmas**: `journal_mode = WAL`, `foreign_keys = ON`, `busy_timeout = 5000`, `temp_store = MEMORY`; `synchronous = NORMAL` on `user.db` (with `PRAGMA wal_checkpoint(TRUNCATE)` on clean shutdown); `synchronous = NORMAL` (or `OFF` during bulk catalog rebuilds) on `cache.db`.
- **Concurrency**: One serialized writer connection + a small pool (2–4) of `SQLITE_OPEN_READ_ONLY` connections behind `warmon-storage` (executed via `tokio::task::spawn_blocking` in `warmon-app`). The GPUI render thread never opens or queries SQLite directly.
- **Migrations**:
  - `user.db`: Forward-only embedded SQL scripts (`migrations/user/0001_init.sql`, …) verified via `_schema_migrations(version INTEGER PK, applied_at_ms INTEGER NOT NULL, sha256 TEXT NOT NULL)` and `PRAGMA user_version`. Before running pending migrations, `warmon-storage` automatically writes a pre-migration backup `user.db.bak-v<old>`.
  - `cache.db`: **Versioned wipe-and-rebuild** — if missing, corrupt, or `PRAGMA user_version != CACHE_SCHEMA_VERSION`, delete and recreate cleanly from `schema/cache.sql` (zero cache migrations).

## 4. Key, Precision, Composite-Key & Timestamp Invariants

1. **Timestamps**: All instants stored as UTC Unix epoch milliseconds (`*_at_ms INTEGER`); calendar buckets as ISO-8601 `TEXT` (`'YYYY-MM-DD'`); DE `LastInventorySync` stored as both 24-hex `TEXT` and decoded `sync_at_ms INTEGER` (`first_8_hex * 1000`).
2. **Non-Null `Market Variant` Composite Keys**: Avoid `NULL` in PKs/unique constraints (`NULL != NULL` in SQLite). Always store `mod_rank INTEGER NOT NULL DEFAULT -1` (`-1` = rankless/unapplicable, `0..=10` = explicit rank) and `subtype TEXT NOT NULL DEFAULT ''` (defaulting missing relic subtype to `'intact'`; excluding `'atragraph'` during mod pricing).
3. **Normalized `Internal Path` & Lowercase `Market Slug`**: Strip `/Lotus/StoreItems/` → `/Lotus/` on ingest while preserving DE case sensitivity; store `market_slug` strictly lowercase (authoritative from `/v2/me` or `HEAD` redirect).
4. **Lossless 64-Bit IDs & Exact Money**: Store unsigned 64-bit Nemesis `fp` / Riven seeds as decimal `TEXT` (lossless `u64`), Riven 30-bit fixed-point roll values as `INTEGER` (`0..=0x3FFFFFFF`), and whole Platinum/Credits/Endo/Ducats as `INTEGER`. Reserve `REAL` for weighted averages, `perTrade` unit prices, drop probabilities, and Vitus Luck stats.
5. **Holdings Uniqueness**: `inventory_holdings` keys uniquely on `(internal_path, item_oid, category, mod_rank, subtype)` where stackable items use `item_oid = ''` and unique instances use their Mongo `$oid`.

## 5. `user.db` Schema & Snapshot Diffing

- **Account & Inventory**:
  - `account_binding` (singleton: `id CHECK (id = 1)`, `account_id TEXT`, `display_name TEXT`, `bound_at_ms INTEGER`, `updated_at_ms INTEGER`) — never stores `nonce`.
  - `inventory_raw_snapshots` (`slot TEXT PK CHECK (slot IN ('latest', 'previous'))`, `raw_json_zstd BLOB NOT NULL`, `last_inventory_sync_oid TEXT`, `sync_at_ms INTEGER NOT NULL`, `sha256 TEXT NOT NULL`, `source TEXT NOT NULL`, `captured_at_ms INTEGER NOT NULL`) — preserves untouched raw UTF-8 JSON for lossless 64-bit export and post-EOM baseline diffing.
  - Normalized current-state tables (replaced atomically inside one write transaction per sync):
    - `inventory_holdings(internal_path, item_oid, category, mod_rank, subtype, quantity, xp, forma_count, polarized, equipped, extra_json)` — `PK (internal_path, item_oid, category, mod_rank, subtype)`, `INDEX (internal_path)`, `INDEX (category)`.
    - `inventory_rivens(item_oid PK, internal_path, compat_path, weapon_slug, polarity, mastery_req, rerolls, mod_rank, is_veiled, challenge_json, fingerprint_raw, buffs_json, curse_json, seed_u64_text, extra_json)` — `INDEX (compat_path)`, `INDEX (weapon_slug)`.
    - `inventory_pending_recipes(item_oid PK, internal_path, completion_at_ms)`.
    - `inventory_syndicates(syndicate_tag PK, standing, title_rank, daily_cap_remaining)`.
    - `inventory_mastery_xp(internal_path PK, xp, mastered, helminth_subsumed, gilded)`.
    - `inventory_currencies(id CHECK (id = 1), platinum, regular_credits, endo, ducats, aya, vitus_essence, updated_at_ms)`.
  - `profile_codex_state(id CHECK (id = 1), account_id, fetched_at_ms, star_chart_json, intrinsics_json, codex_scans_json, loadouts_json, raw_profile_zstd)`.
- **Post-EOM Snapshot Diffing Rules**:
  - Accept resident heap snapshot only when `sync_at_ms > baseline.sync_at_ms && sync_at_ms >= mission_ended_at_ms - 30_000`.
  - Positive gains only: sum `ItemCount` deltas by normalized `Internal Path` across all stackable arrays, count newly appearing `ItemId` OIDs in non-stacking arrays **excluding** `PendingRecipes`, `PendingTrades`, and `PersonalTechProjects`, and add positive `RegularCredits` / `FusionPoints` deltas.
- **Import Batches & Rollback**:
  - `import_batches(id TEXT PK, kind TEXT NOT NULL, source_filename TEXT NOT NULL, imported_at_ms INTEGER NOT NULL, inserted_count INTEGER NOT NULL, skipped_count INTEGER NOT NULL, rolled_back_at_ms INTEGER)`.
- **Trade Ledger & Matching (Unbounded — no 2,000-row cap or yearly `.json.gz` rotation)**:
  - `trades(id TEXT PK, occurred_at_ms INTEGER NOT NULL, trade_type TEXT NOT NULL, partner_name TEXT, plat_gained INTEGER NOT NULL, plat_spent INTEGER NOT NULL, credits_tax INTEGER, source TEXT NOT NULL, source_record_id TEXT UNIQUE, import_batch_id TEXT REFERENCES import_batches(id), log_stamp TEXT, notes TEXT, edited_at_ms INTEGER)` — `INDEX (occurred_at_ms DESC)`, `INDEX (partner_name, occurred_at_ms DESC)`, `INDEX (trade_type, occurred_at_ms DESC)`, `INDEX (import_batch_id)`.
  - `trade_items(id INTEGER PK, trade_id TEXT NOT NULL REFERENCES trades(id) ON DELETE CASCADE, direction TEXT NOT NULL, internal_path TEXT, market_slug TEXT, item_name TEXT NOT NULL, quantity INTEGER NOT NULL, mod_rank INTEGER NOT NULL DEFAULT -1, subtype TEXT NOT NULL DEFAULT '')` — `INDEX (trade_id)`, `INDEX (market_slug)`, `INDEX (internal_path)`.
  - `trade_order_matches(id INTEGER PK, trade_id TEXT NOT NULL REFERENCES trades(id) ON DELETE CASCADE, match_stage TEXT NOT NULL, wfm_order_id TEXT, wfm_contract_id TEXT, matched_slug TEXT, closed_qty INTEGER, status TEXT NOT NULL, matched_at_ms INTEGER NOT NULL)` — `INDEX (trade_id)`, `INDEX (wfm_order_id)`.
- **Long-Term Market History, Baro Visits & Daily Wealth**:
  - `wfm_price_history_daily(market_slug TEXT NOT NULL, mod_rank INTEGER NOT NULL DEFAULT -1, subtype TEXT NOT NULL DEFAULT '', day_utc TEXT NOT NULL, volume INTEGER NOT NULL, min_price REAL, max_price REAL, open_price REAL, closed_price REAL, avg_price REAL, wa_price REAL, median REAL, donch_top REAL, donch_bot REAL, PRIMARY KEY (market_slug, mod_rank, subtype, day_utc))` — kept in `user.db` so locally accrued `>90d` history survives `cache.db` rebuilds.
  - `baro_visits(visit_id TEXT PK, arrived_at_ms INTEGER NOT NULL, departed_at_ms INTEGER, relay_location TEXT, source TEXT NOT NULL)` + `baro_visit_items(visit_id TEXT NOT NULL REFERENCES baro_visits(visit_id) ON DELETE CASCADE, internal_path TEXT NOT NULL, item_name TEXT NOT NULL, ducats INTEGER, credits INTEGER, PRIMARY KEY (visit_id, internal_path))` — seeded once from the offline baseline and automatically upserted on live Baro weekends so accrued history survives `cache.db` wipes.
  - `daily_wealth_snapshots(day_local TEXT PK, captured_at_ms INTEGER NOT NULL, platinum INTEGER, credits INTEGER, endo INTEGER, ducats INTEGER, aya INTEGER, vitus INTEGER, inventory_value_plat INTEGER, mastery_xp INTEGER, relics_opened INTEGER, trades_count INTEGER, extra_resources_json TEXT, import_batch_id TEXT REFERENCES import_batches(id))` — `INDEX (import_batch_id)`.
- **Run Histories**:
  - `mission_runs(id TEXT PK, ended_at_ms INTEGER NOT NULL, mission_type TEXT, location TEXT, end_reason TEXT, credits_gained INTEGER NOT NULL, endo_gained INTEGER NOT NULL, est_plat REAL, est_ducats INTEGER, sync_oid TEXT, is_approximate INTEGER NOT NULL DEFAULT 0)` — `INDEX (ended_at_ms DESC)`, `INDEX (mission_type, ended_at_ms DESC)`.
  - `mission_run_items(run_id TEXT NOT NULL REFERENCES mission_runs(id) ON DELETE CASCADE, internal_path TEXT NOT NULL, item_name TEXT NOT NULL, quantity INTEGER NOT NULL, est_plat_unit REAL, est_ducats_unit INTEGER, PRIMARY KEY (run_id, internal_path))` — `INDEX (internal_path)`.
  - `arbi_runs(id TEXT PK, started_at_ms INTEGER NOT NULL, ended_at_ms INTEGER, node_id TEXT NOT NULL, mission_type TEXT NOT NULL, waves_per_rotation INTEGER NOT NULL, active_duration_ms INTEGER NOT NULL, rotations INTEGER NOT NULL, drones_killed INTEGER NOT NULL, valid_enemies_killed INTEGER NOT NULL, avg_drone_interval_ms REAL, expected_vitus_mean REAL, expected_vitus_std REAL, luck_percentile REAL, actual_vitus INTEGER, quantiles_json TEXT, squad_json TEXT, saturation_bins_json TEXT, spawn_coords_json TEXT, end_reason TEXT NOT NULL, source TEXT NOT NULL, raw_log_relpath TEXT, tags_json TEXT, notes TEXT)` — `INDEX (started_at_ms DESC)`, `INDEX (node_id, started_at_ms DESC)`.
  - `pt_runs(id TEXT PK, started_at_ms INTEGER NOT NULL, ended_at_ms INTEGER, flight_ms INTEGER, flight_unreliable INTEGER NOT NULL, total_ms INTEGER NOT NULL, complete INTEGER NOT NULL, bugged INTEGER NOT NULL, host_migration INTEGER NOT NULL, end_reason TEXT NOT NULL, source TEXT NOT NULL, squad_json TEXT, phases_json TEXT NOT NULL, raw_log_relpath TEXT, tags_json TEXT, notes TEXT)` — `INDEX (started_at_ms DESC)`, `INDEX (complete, total_ms ASC)`.
- **User Rules, Pins, Alerts, Notifications & Bulk Sell Journal**:
  - `safety_rules_config(id CHECK (id = 1), rules_json TEXT NOT NULL, default_spare INTEGER NOT NULL)` + `safety_item_overrides(internal_path PK, locked INTEGER NOT NULL DEFAULT 0, spare_override INTEGER, set_keep_override INTEGER)`.
  - `user_pins(kind TEXT NOT NULL, target_key TEXT NOT NULL, payload_json TEXT, created_at_ms INTEGER NOT NULL, PRIMARY KEY (kind, target_key))` — covers Foundry pinned blueprints, Mastery pinned goals, Relic Planner pinned qualities / `neededRewardKeys`, Favorite Arbitration nodes, one-off Arbitration reminders, Daily/Weekly checklist state, Syndicate target ranks & "Already paid" overrides, Analytics category overrides, Wiki saved searches, and Named Saved Selections (`kind = 'saved_selection'`).
  - `market_alert_rules(id TEXT PK, kind TEXT NOT NULL, enabled INTEGER NOT NULL, config_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL)`, `market_alert_seen(rule_id TEXT NOT NULL, seen_key TEXT NOT NULL, seen_at_ms INTEGER NOT NULL, PRIMARY KEY (rule_id, seen_key))`, `market_alert_hits(id INTEGER PK, rule_id TEXT NOT NULL, triggered_at_ms INTEGER NOT NULL, summary TEXT NOT NULL, payload_json TEXT)` — `INDEX (triggered_at_ms DESC)`.
  - `notification_log(id INTEGER PK, kind TEXT NOT NULL, source TEXT NOT NULL, title TEXT NOT NULL, body TEXT, payload_json TEXT, created_at_ms INTEGER NOT NULL, read INTEGER NOT NULL DEFAULT 0)` — pruned to last 500 entries.
  - `bulk_sell_batches(id TEXT PK, created_at_ms INTEGER NOT NULL, status TEXT NOT NULL, summary_json TEXT)` + `bulk_sell_intents(id TEXT PK, batch_id TEXT NOT NULL REFERENCES bulk_sell_batches(id) ON DELETE CASCADE, market_slug TEXT NOT NULL, wfm_item_id TEXT NOT NULL, mod_rank INTEGER NOT NULL DEFAULT -1, subtype TEXT NOT NULL DEFAULT '', action TEXT NOT NULL, existing_order_id TEXT, target_platinum INTEGER NOT NULL, target_quantity INTEGER NOT NULL, per_trade INTEGER, visible INTEGER NOT NULL, state TEXT NOT NULL CHECK (state IN ('pending', 'in_flight', 'succeeded', 'failed', 'reconciled')), wfm_order_id TEXT, error_text TEXT, updated_at_ms INTEGER NOT NULL)` — `INDEX (batch_id, state)`.

## 6. `cache.db` Schema & Indexing (`FTS5`)

- **Upstream Sync Tracking**: `upstream_sync_meta(source_key PK, etag TEXT, version_hash TEXT, last_fetched_at_ms INTEGER NOT NULL, expires_at_ms INTEGER)`.
- **Static & Semi-Static Game Catalogs (Hybrid Relational + `extra_json`)**:
  - `catalog_items(internal_path PK, category TEXT NOT NULL, name_en TEXT NOT NULL, localized_names_json TEXT, mastery_req INTEGER, tradable INTEGER NOT NULL DEFAULT 0, vaulted INTEGER NOT NULL DEFAULT 0, ducats INTEGER, max_rank INTEGER, texture_path TEXT, extra_json TEXT)` — `INDEX (category)`, `INDEX (name_en COLLATE NOCASE)`.
  - `catalog_recipes(recipe_path PK, result_path TEXT NOT NULL, result_count INTEGER NOT NULL DEFAULT 1, build_time_sec INTEGER, build_price INTEGER, extra_json TEXT)` — `INDEX (result_path)`.
  - `catalog_recipe_ingredients(recipe_path TEXT NOT NULL REFERENCES catalog_recipes(recipe_path) ON DELETE CASCADE, ingredient_path TEXT NOT NULL, count INTEGER NOT NULL, PRIMARY KEY (recipe_path, ingredient_path))` — `INDEX (ingredient_path)`.
  - `catalog_relics(relic_path PK, tier TEXT NOT NULL, code TEXT NOT NULL, name_en TEXT NOT NULL, market_slug TEXT, vaulted INTEGER NOT NULL DEFAULT 0)` + `catalog_relic_rewards(relic_path TEXT NOT NULL REFERENCES catalog_relics(relic_path) ON DELETE CASCADE, reward_name TEXT NOT NULL, reward_internal_path TEXT, reward_market_slug TEXT, rarity TEXT NOT NULL, chance_intact REAL NOT NULL, ducats INTEGER, PRIMARY KEY (relic_path, reward_name))` — `INDEX (reward_market_slug)`, `INDEX (reward_internal_path)`.
  - `catalog_drops(id INTEGER PK, item_name TEXT NOT NULL, internal_path TEXT, source_kind TEXT NOT NULL, location TEXT NOT NULL, rotation TEXT, rarity TEXT, chance REAL NOT NULL)` — `INDEX (internal_path)`, `INDEX (item_name COLLATE NOCASE)`, `INDEX (location)`.
  - `catalog_riven_weapons(slug PK, internal_path TEXT, weapon_group TEXT, riven_type TEXT, disposition REAL, extra_json TEXT)`, `catalog_riven_attributes(url_name PK, effect TEXT, positive_only INTEGER, negative_only INTEGER, exclusive_to_json TEXT, extra_json TEXT)`, `catalog_riven_good_rolls(weapon_key PK, mandatory_json TEXT, optional_json TEXT, accepted_bad_json TEXT, updated_at_ms INTEGER NOT NULL)`.
  - `arbi_schedule(epoch_sec INTEGER PK, node_id TEXT NOT NULL)` — `INDEX (node_id, epoch_sec)`.
- **WFM Catalog & Ephemeral Market State**:
  - `wfm_items(item_id TEXT PK, slug TEXT NOT NULL UNIQUE, internal_path TEXT, tags_json TEXT, ducats INTEGER, trading_tax INTEGER, tradable INTEGER NOT NULL DEFAULT 1, set_root INTEGER NOT NULL DEFAULT 0, max_rank INTEGER, subtypes_json TEXT, detail_hydrated_at_ms INTEGER)` — `INDEX (internal_path)`.
  - `wfm_item_sets(set_slug TEXT NOT NULL, part_slug TEXT NOT NULL, quantity_in_set INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (set_slug, part_slug))` — `INDEX (part_slug)`.
  - `wfm_price_snapshots(market_slug TEXT NOT NULL, mod_rank INTEGER NOT NULL DEFAULT -1, subtype TEXT NOT NULL DEFAULT '', top_sell_json TEXT, top_buy_json TEXT, live_min_sell INTEGER, live_max_buy INTEGER, wa_price_48h REAL, median_48h REAL, volume_48h INTEGER, hydrated_at_ms INTEGER NOT NULL, priority_tier INTEGER NOT NULL DEFAULT 2, PRIMARY KEY (market_slug, mod_rank, subtype))` — `INDEX (hydrated_at_ms ASC)`, `INDEX (priority_tier, hydrated_at_ms ASC)`.
  - `wfm_my_orders(order_id TEXT PK, item_id TEXT NOT NULL, market_slug TEXT NOT NULL, order_type TEXT NOT NULL, platinum INTEGER NOT NULL, quantity INTEGER NOT NULL, per_trade INTEGER, mod_rank INTEGER NOT NULL DEFAULT -1, subtype TEXT NOT NULL DEFAULT '', amber_stars INTEGER, cyan_stars INTEGER, visible INTEGER NOT NULL, synced_at_ms INTEGER NOT NULL)` — `INDEX (market_slug, order_type)`.
  - `wfm_my_riven_contracts(contract_id TEXT PK, weapon_slug TEXT NOT NULL, riven_name TEXT NOT NULL, buyout_price INTEGER, starting_price INTEGER, top_bid INTEGER, is_direct_sell INTEGER NOT NULL, visible INTEGER NOT NULL, closed INTEGER NOT NULL, payload_json TEXT NOT NULL, synced_at_ms INTEGER NOT NULL)`.
- **Icon Cache Index**: `icon_cache_index(source_key TEXT PK, sha256 TEXT NOT NULL, ext TEXT NOT NULL, byte_size INTEGER NOT NULL, last_accessed_at_ms INTEGER NOT NULL)` — `INDEX (last_accessed_at_ms ASC)`.
- **Full-Text Search (`FTS5`)**:
  - `catalog_search_fts` (`USING fts5(internal_path UNINDEXED, name_en, localized_names, market_slug, category, tags, tokenize='unicode61', prefix='2 3')`).
  - `drops_search_fts` (`USING fts5(drop_id UNINDEXED, item_name, location, source_kind, tokenize='unicode61', prefix='2 3')`).
