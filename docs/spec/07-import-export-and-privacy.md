# Import, Export, Backup & Privacy Workflows

Extends [ADR-0002](../adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md) and [ADR-0003](../adr/0003-dual-sqlite-storage-and-persistence-boundary.md) with canonical terms **Import Batch**, **Diagnostic Bundle**, and **User Backup** in [GLOSSARY.md](../../GLOSSARY.md).

## 1. Inventory Imports (`inventory.json` & AlecaFrame `lastData.dat`) and Lossless Export

- **Unified pure decoder (`warmon-domain`)**:
  - Hard file cap: **`50 MiB`**.
  - **AlecaFrame `lastData.dat`**: Decrypt **AES-128-CBC + PKCS#7** using fixed key `"LEO-ALEC\tEO-ALEC"` (`4c454f2d414c454309454f2d414c4543`) and IV `"12FGB36-LE3-q=9\0"` (`313246474233362d4c45332d713d3900`), then UTF-8 decode. Reject invalid padding or non-UTF-8 payloads with a clear decryption error.
  - **Recursive envelope unwrapping**: Check keys in priority order (`InventoryJson`, `inventoryJson`, `inventory_json`, `payload`, `data`) up to **max depth 6**, supporting both nested JSON objects and double-encoded JSON strings.
  - **Shape & dedup validation**: Require an object containing at least one array among `Suits`, `RawUpgrades`, `Upgrades`, `Arcanes`, `LevelKeys`, `MiscItems`. Compute raw UTF-8 `SHA-256` to skip byte-identical reloads cleanly.
- **Watch vs. One-Time Import Semantics**:
  - Picking an `inventory.json` or `lastData.dat` in UI offers an explicit choice between **"Watch this file"** (switches active `InventorySource` to `InventoryFile` or `AlecaFrame` with `notify` + `500 ms` write-stability debounce + `2 s` stat-poll fallback) and **"One-time snapshot import"** (updates **Inventory Baseline** and normalized inventory tables without changing `InventorySource`, displaying a warning if `LiveMemory` is actively polling).
  - **Stale snapshot & diff guards**: If a one-time import's `LastInventorySync` timestamp is older than `inventory_raw_snapshots(slot = 'latest')`, prompt for confirmation before replacing. Manual one-time imports **never** generate a synthetic **Mission Run** reward diff against the prior baseline.
- **Single-Account Mismatch Guard**:
  - When an imported inventory payload contains an `AccountId` differing from `user.db`'s `account_binding.account_id`, refuse by default and present a modal offering **Cancel** or **Rebind & replace inventory** (reminding the user that `--data-dir` isolates alt accounts).
  - Payloads that omit `AccountId` (e.g., stripped exports) are accepted without clearing or modifying the existing `account_binding`.
- **Lossless 64-Bit `inventory.json` Export**:
  - Manual export reads `inventory_raw_snapshots(slot = 'latest').raw_json_zstd`, decompresses it, and formats it with a **token-level JSON pretty-printer** (preserving exact 64-bit integer literals such as Nemesis `fp` and Riven seeds without `f64` round-tripping).
  - Default filename: `warmon-inventory-YYYY-MM-DD.json`. Written via atomic temp-file + rename. WarMon never auto-writes plaintext `inventory.json` to disk in `LiveMemory` mode.

## 2. GDPR Trade-CSV/JSON & Legacy AlecaFrame Trade/Stats Imports

- **Supported Formats & Caps (all parsers pure in `warmon-domain`)**:
  - **GDPR heuristic trade imports**: `50 MiB` cap, max **`50,000` rows**, max **`12` items/trade**, max `160`-char item name. Accepts JSON (root array or top/1-level nested array prioritizing `/trade|transaction|record|histor|purchase|sale/i`) or RFC-4180 CSV (auto-detecting `,` / `;` / `\t` by header column count, falling back from JSON to CSV on parse failure). Uses 3-tier semantic header matching (`date`, `type`, `itemsGiven`, `itemsReceived`, `items`, `platinum`, `credits`, `tax`, `quantity`, `partner`), locale-aware numeric separator inference (`1,234.56` vs. `1.234,56`), and item splitting (`;`, `|`, ` + `, `,` with `Nx Name` / `Name x N`).
  - **Column-wide ambiguous date inference**: Parse Unix seconds/ms, ISO-8601, `YYYY-MM-DD`, and `DD.MM.YYYY` directly. For slash-delimited dates (`M/D/YYYY` vs. `D/M/YYYY`), **scan the entire date column first** — switching the whole column to `DD/MM/YYYY` if *any* row has `first_field > 12`, otherwise defaulting to `MM/DD/YYYY` — and expose a `MDY` / `DMY` override selector in the preview dialog that immediately re-runs staging.
  - **Legacy AlecaFrame JSON exports**: `50 MiB` cap.
    - *Daily stats*: Accepts root array or `{ generalDataPoints | history | data }` (up to `10,000` rows), supporting both AlecaFrame (`ts`, `platGain`/`platDelta`/`plat`, `credits`/`endo`/`ducats`/`aya`/`vitus`, `relicsOpened`/`relicOpened`, `daysPlayed`, `trades`/`dailyTrades`) and WarMon/WFHelper `DailyStatEntry` payloads; drops unknown resource IDs so hand-edited files cannot bloat persisted maps.
    - *Trade log*: Accepts `{ trades: [...] }` (up to `50,000` rows), mapping numeric `type` (`0 = sale`, `1 = purchase`, `2 = trade`), `tx` (`given`) / `rx` (`received`), filtering `/AF_Special/Platinum`, stripping trailing PUA platform glyphs (`[\uE000-\uF8FF\uF0000-\uFFFFD]+$`) from `user`, and generating readable fallback names when `displayName` is empty or starts with `/` (e.g., `/AF_Special/Imprint/...`).
- **Two-Phase Staged Preview (`Stage → Preview → Commit`)**:
  - Both GDPR and AlecaFrame imports stage an in-memory **Import Batch** preview before writing to `user.db`, surfacing full summary counts and a preview table (capped at 100 rows) sorted problems-first: **`rejected` → `unresolved` → `parsed` → `duplicate`**.
  - **Unresolved catalog items**: Accepted into the **Trade Ledger** with `internal_path = NULL, market_slug = NULL` and raw `item_name` preserved so Platinum P&L remains complete while catalog enrichment / Worth-Today skips unresolved lines.
  - **Hard row rejections**: Reject rows missing a parseable timestamp, having zero platinum *and* zero items, or carrying out-of-range dates (`< 2013-01-01` or `> now + 48 h`).
- **Deduplication Rules**:
  - **Layer 1 — Exact re-import (`trades.source_record_id UNIQUE`, `SHA-256`)**:
    - GDPR: `gdpr-v1:<sha256(sorted("normKey=val") + "#" + occurrence_in_file)>`
    - AlecaFrame: `aleca-v1:<sha256(utc_iso_sec | plat_delta | norm_partner | sorted(dir:norm_name:qty) + "#" + occurrence_in_file)>`
  - **Layer 2 — Cross-source overlap against existing `live` `EE.log` trades**:
    - Match on `(trade_type, plat_gained - plat_spent, sorted(norm_name:qty))` within **`±24 hours`** with compatible partner (blank matches any; non-blank matches case-insensitively), using **1:1 consumption** so genuine identical same-day trades survive.
- **AlecaFrame Daily Stats Merge Policy**:
  - Default to **"Fill missing days only"** (`INSERT OR IGNORE` on `daily_wealth_snapshots.day_local`, preserving WarMon's own recorded days), with an explicit opt-in checkbox to overwrite overlapping days (clearly labeled as non-reversible by batch rollback).
- **One-Click Batch Rollback (`user.db::import_batches`)**:
  - Rolling back an **Import Batch** deletes only unmodified rows matching `import_batch_id`: trades manually edited by the user (`edited_at_ms IS NOT NULL`) are preserved and reported in the rollback summary.

## 3. `EE.log` Segment Imports for Arbitration & Profit-Taker Runs

- **Unified Streaming Importer**:
  - Accepts `.log` and `.log.gz` files opened read-only with shared access (safe against a live Warframe `EE.log`).
  - Streams line-by-line up to **`256 MiB` uncompressed** (enforcing a hard decompressed byte ceiling on `.log.gz` to block gzip bombs; never buffering whole logs in RAM).
  - Replays lines through the exact same `warmon-domain::TelemetryReducer` file-line path used during live tracking, extracting both **Arbitration Runs** and **Profit-Taker Runs** in one pass (or scoped to the invoking view tab).
- **Wall-Clock Anchoring**:
  - Parse `Sys [Diag]: Current time: ... [UTC: ...]` from log headers to compute `game_time_zero_ms = utc_ms - line_ts_ms`; when absent (truncated/sliced logs), anchor via `file_mtime_ms - max(0, last_ts_sec - run_start_sec) * 1000`.
- **Host/Quality Parity & Summary Reporting**:
  - Apply the exact same persistence filters as live runs (`host_telemetry && rotations >= 2` for Arbitration; `confirmed && host_telemetry && phases > 0` for Profit-Taker), returning an explicit UI breakdown (`imported`, `duplicates_skipped`, `non_host_skipped`, `too_short_skipped`).
- **Deduplication & Slice Archival**:
  - Deduplicate against existing `arbi_runs` / `pt_runs` by run content fingerprint (Arbi: `node_id | mission_type | rotations | drones_killed | valid_enemies_killed | round(active_duration_ms / 1000)`; PT: `complete | bugged | round(total_ms / 100) | phase_splits_hash`) within **`±60 s`** of `started_at_ms`, or identical raw-slice `SHA-256`.
  - Archive **only** the extracted per-run slice to `<data_dir>/logs/runs/{arbi,pt}/<run_id>.log.gz`.

## 4. Export Surface, Partner Redaction, CSV Hardening & User Backups

- **Trade Ledger Exports (CSV & JSON)**:
  - Scope selector: **Current view filter / date range** or **Full Trade Ledger**.
  - **Partner-name privacy**: Persisted **`include_partner_names`** toggle defaulting to **`false` (redacted by default)**. When `false`, partner names are omitted/blank in both CSV and JSON exports.
  - **CSV hardening (applies to all CSV exports)**: UTF-8, strict RFC-4180 quoting, and mandatory **spreadsheet formula-injection neutralization** — prefix any string cell beginning with `=`, `+`, `-`, `@`, `\t`, or `\r` with a leading `'` (leaving numeric columns unprefixed).
- **Complete Export & Portable Customization Surface**:
  1. Lossless 64-bit `inventory.json` (§1).
  2. Trade Ledger CSV & JSON (above).
  3. Daily Wealth / Stats CSV & JSON.
  4. Arbitration & Profit-Taker raw run log (`.log` / `.log.gz`, sanitized on export by default per §5) and run summary PNG.
  5. **Workspaces, Themes, and Market Alert Rules** JSON export/import: `2 MiB` import cap, strict schema/type validation (valid hex colors, numeric bounds, stripping any unknown or secret/webhook fields), resolving name collisions by appending ` (Imported)` instead of overwriting.
- **One-Click `User Backup` & Verified In-App Restore (`.zip`)**:
  - **Backup**: Uses SQLite's Online Backup API (`sqlite3_backup`) to snapshot `user.db` safely while live, bundling `user.db`, `config.toml`, `overlay.toml`, `workspaces.toml`, `themes/`, and optional `logs/runs/` into a `.zip` with a `manifest.json` (`schema_version`, `created_at_ms`, file SHA-256s). Explicitly **excludes** `cache.db`, icon caches, OCR debug captures, and OS keyring secrets.
  - **Restore**: Rejects zip-slip traversal paths and symlinks, verifies `user.db` via `PRAGMA quick_check` and `PRAGMA user_version <= CURRENT_SCHEMA_VERSION`, saves an automatic `user.db.bak-pre-restore`, swaps files atomically, and prompts a clean app restart (informing the user that OS keyring secrets such as WFM sessions and webhook URLs are never backed up and must be re-entered on a new machine).

## 5. Privacy Sanitization, Diagnostic Bundles & Cleanup Controls

- **Always-On Runtime Log Scrubber (`tracing` sink before disk write)**:
  - Every log line written to rotating app logs passes through a mandatory redaction filter that scrubs:
    - DE auth/profile query parameters (`?accountId=<24-hex>&nonce=<digits>` → `?accountId=[redacted]&nonce=[redacted]`, standalone `nonce=\d+`, `playerId=<24-hex>`)
    - HTTP/WFM secrets (`Authorization:`, `Cookie:`, `Set-Cookie:`, Bearer/JWT `eyJ...` tokens)
    - Notification webhook URLs (`https://<host>/api/webhooks/<redacted>` and generic webhook query/path tokens)
    - OS user profile paths (`C:\Users\<user>`, `/home/<user>`, `/Users/<user>`, plus URL-encoded `%5c`/`%2f` variants → `[redacted]`).
- **Raw Run-Log Export Sanitization**:
  - Local `logs/runs/{arbi,pt}/<run_id>.log.gz` archives remain untouched for deterministic re-parsing.
  - Exporting a raw Arbitration or Profit-Taker log provides a **default-ON "Sanitize paths, IPs & session tokens"** toggle that scrubs OS profile paths, IPv4/IPv6 addresses (e.g., `Net [Info]:` lines), and any accidental `Logging in as` / `accountId` / `nonce` lines while preserving squadmate IGNs and all run telemetry needed by community analyzers.
- **Shareable `Diagnostic Bundle` (`Export Diagnostics (.zip)`)**:
  - Packages scrubbed app logs, `TelemetryHealth`, `NetworkHealth`, `Overlay Health`, `NotificationHealth`, OS/GPU/display metadata, and a redacted non-secret `config.toml` summary — additionally scrubbing `account_id`, WFM `market_slug`, whisper senders, trade partners, and squadmate IGNs to `[redacted]`.
  - **Never** includes `user.db`, `inventory.json`, raw `EE.log`, or OS keyring secrets.
- **OCR Debug Captures (`ocr_debug_images_enabled`, default `false`)**:
  - Saves **cropped OCR ROI regions only** (reward-slot strips / riven-card crop — never full-screen captures that could leak chat tabs, IGNs, or desktop notifications).
  - Stored under `<data_dir>/debug/ocr/` in a **rolling ring buffer capped at the last 20 captures**, accompanied by a visible Settings privacy warning banner, a one-click **"Purge Debug Captures"** button, and **automatic purge when toggled off**.
- **Granular Settings Cleanup & Reset Controls**:
  1. **Clear Caches**: Wipes `cache.db` (rebuilt cleanly on next sync) and `cache/icons/`.
  2. **Purge OCR Debug Captures**: Deletes `<data_dir>/debug/ocr/`.
  3. **Factory Reset**: Behind a typed confirmation prompt, wipes `user.db`, TOML configs, `logs/runs/`, debug captures, and WarMon OS keyring entries.
