# WarMon Coding Standards

Judgement-call standards for code review. Mechanical invariants (formatting, `clippy::pedantic`, `unwrap_used`, 7-crate DAG, `unsafe` boundaries, `cargo deny`) are enforced by `cargo xtask check-all`.

## Orchestration & Concurrency (`warmon-app`)

- **Isolate UI-latency paths from sequential network I/O**: Keep commands that block on upstream HTTP or process scans (`RefreshWorldState`, `SyncInventoryNow`, `RefreshCatalog`, Wiki scrapes) from head-of-line blocking UI-facing hydration (such as `EnsureIcons` or local cache reads). Route latency-sensitive lookups through a dedicated channel or spawned task.
- **Stream batch work incrementally**: When fetching multi-item batches (icons, market snapshots), flush resolved items incrementally on a count or short timer cadence so a single slow or 404 upstream URL cannot stall the rest of the batch.
- **Mutate shared `watch` slices atomically**: Whenever multiple tasks can update the same `tokio::sync::watch::Sender<Arc<T>>` (e.g., `cat_tx`), update through `send_modify` rather than `borrow().clone()` + `send()` to prevent lost updates.
- **Batch SQLite writes**: Group repeated per-item reads/updates (like icon LRU touches or bulk upserts) into a single transaction on the blocking pool instead of issuing per-item auto-commit statements on async worker threads.

## Module Structure

- **Extract cohesive submodules over growing monoliths**: `crates/warmon-app/src/lib.rs` and `crates/warmon-ui/src/shell.rs` are already large. Place new subsystems (workers, logging, importers, view helpers) in focused submodules and keep `lib.rs` / `shell.rs` as wiring.

## Privacy & Logging

- **Scrub all persisted diagnostics**: Route file logs, crash/diagnostic bundles, and replay outputs through `PrivacyScrubber` (`warmon-domain`). Log counts, durations, and sanitized paths—never raw `accountId`, `nonce`, auth tokens, squadmate IGNs, or webhook URLs.

## UI & Iconography (`warmon-ui` / `warmon-network`)

- **Two-tier icon mapping**:
  - Warframe concepts (Sidebar tabs, categories, Warframes, weapons, Blueprints, Mastered/Vaulted/Helminth emblems, Relics, currencies, polarities, factions, cycles) use official DE/Wiki/`browse.wf` art via either bundled `crates/warmon-ui/assets/nav/` (`NavIcon::Bundled`, 48×48 with ≥2px transparent margin per `ADR-0007`) or runtime `OFFICIAL_WARFRAME_UI_ICONS` + `game_icon(...)`.
  - Generic desktop chrome (search, chevrons, filter toggles, checkmarks, close buttons, offline fallback placeholders) uses `ui_icon(IconName::...)`.

## Testing

- **Keep tests deterministic and offline**: Use `tempfile`, in-memory SQLite, and loopback `tokio::net::TcpListener` mocks rather than live upstream endpoints so CI stays tight and flake-free.
