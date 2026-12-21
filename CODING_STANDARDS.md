# WarMon Coding Standards

Judgement-call standards for code review. Mechanical invariants (formatting, `clippy::pedantic`, `unwrap_used`, 7-crate DAG, `unsafe` boundaries, SVG tinting, theme-token discipline, `cargo deny`) are enforced by `cargo xtask check-all`.

## Top-Level UI Directive (`warmon-ui`)

- **Keep the UI regularised via reusable primitives**: Reject hand-rolled headers, tabs, buttons, chips, popovers, search inputs, tags, toggle rows, or ad-hoc card/empty-state chrome in views when a primitive exists in `crates/warmon-ui/src/primitives.rs` or `crates/warmon-ui/src/components.rs`. If a new UI building block is needed in more than one view, extract it into `primitives.rs` and document it in `docs/GPUI_PATTERNS.md` so the design language stays identical across the entire application.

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

- **Official Warframe iconography & GPUI idioms**: Enforce the two-tier icon mapping in `.agents/rules/official-warframe-icons.md` (`ADR-0007`), the top-level **UI Consistency & Reusable Primitives** directive in `docs/STYLE_GUIDE.md`, and the primitive catalog / overlay / virtualization conventions in `docs/GPUI_PATTERNS.md` (sharp Orokin visual grammar, `WarMonTheme` tokens only, centered modals, overlaid popovers with outside-click backdrop and zero layout shift).

## Domain Classifiers (`warmon-domain`)

- **Verify catalog & inventory classifiers against live `cache.db`**: Check real `catalog_items` categories and internal path prefixes (e.g., resources under `/KubrowPet/`, exalted weapons under `/Powersuits/`, non-mastery modular sub-parts) so synthetic unit tests do not mask leaks on live DE exports.

## Testing

- **Keep tests deterministic and offline**: Use `tempfile`, in-memory SQLite, and loopback `tokio::net::TcpListener` mocks rather than live upstream endpoints so CI stays tight and flake-free.
