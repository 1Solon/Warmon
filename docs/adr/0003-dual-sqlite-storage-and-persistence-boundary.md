# Dual-SQLite Storage (`user.db` + `cache.db`) and Four-Way Persistence Boundary

We split WarMon's embedded SQLite persistence (`rusqlite` in WAL mode) into two databases — **`user.db`** for irreplaceable single-account user state, history, and locally accrued `>90d` market price history (`wfm_price_history_daily`), and **`cache.db`** for 100% wipeable, rebuildable upstream game catalogs, drop tables, ephemeral `warframe.market` snapshots, and `FTS5` search indexes — paired with a strict four-way persistence boundary: UI preferences/layouts/workspaces/themes in TOML, secrets (WFM JWTs, webhook URLs) in the OS keyring, large immutable binary/archive blobs (content-addressed icons, gzipped `EE.log` run slices) on disk, and all domain entities/rules/pins/history in SQLite. `user.db` uses forward-only embedded SQL migrations with automatic pre-migration backups (`user.db.bak-v<N>`), while `cache.db` uses versioned wipe-and-rebuild (`PRAGMA user_version == CACHE_SCHEMA_VERSION`) with zero cache migrations.

## Considered Options

- **Single `warmon.db` for both user data and upstream caches:** Rejected because ~20k DE Public Export items, ~60k drop rows, and frequent WFM snapshot churn would bloat and fragment user backups, and schema changes to upstream caches would force brittle migrations instead of a clean rebuild.
- **Placing `wfm_price_history_daily` inside `cache.db`:** Rejected because WarMon operates standalone without a hosted backend; once closed-sale statistics age past `warframe.market`'s rolling 90-day window, locally accrued history is irreplaceable and must survive a cache wipe.
- **Keeping WFHelper's flat JSON / `localStorage` / yearly `.json.gz` trade rotation:** Rejected because flat JSON rewrite cost forced artificial caps (2,000 live trades, 10,000 missions), prevented indexed cross-queries, and split domain state (Safe-to-Sell rules, pins, overrides) into ad-hoc UI storage.
- **First-class multi-account `account_id` foreign keys on every table:** Rejected because offline `inventory.json` / AlecaFrame imports often precede live `account_id` discovery; single-account binding per `user.db` (with a mismatch confirmation guard and `--data-dir` isolation for alts) keeps queries and indexes clean without risking silent cross-account corruption.

## Consequences

- User backups are self-contained in `user.db` (+ optional TOML configs and `logs/runs/*.log.gz`), while corrupt or schema-bumped `cache.db` files self-heal automatically on startup by recreating from `schema/cache.sql` and re-hydrating from upstream APIs.
- Queries joining user holdings/trades against catalog metadata run via in-memory `warmon-app` snapshots or short-lived `ATTACH DATABASE` reads, never by mutating across both databases in one transaction.
- `user.db` stores unbounded trade ledger and mission reward history without yearly archive rotation, and keeps a zstd-compressed `latest`/`previous` raw DE `inventory.json` baseline to preserve lossless 64-bit Nemesis/Riven seed export alongside normalized inventory tables.
- Non-null composite sentinels (`mod_rank = -1`, `subtype = ''`, `item_oid = ''`) are mandatory on unique keys across both databases to avoid SQLite's `NULL != NULL` duplicate-row pitfall.
