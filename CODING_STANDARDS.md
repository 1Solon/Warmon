# WarMon Coding Standards

Judgement-call standards for code review. Mechanical invariants (formatting, `clippy::pedantic`, `unwrap_used`, 7-crate DAG, `unsafe` boundaries, SVG/icon/theme/radius/`I18n::default()`/config-patch guards, atomic `watch` sends, bounded HTTP response reads, `cargo deny`) are enforced automatically by `cargo xtask check-all`.

## Top-Level UI Directive (`warmon-ui`)

- **Keep the UI regularised via reusable primitives**: Compose views and overlays from the canonical primitive catalog in `docs/GPUI_PATTERNS.md` §5 (`crates/warmon-ui/src/primitives.rs` / `components.rs`) instead of hand-rolling view chrome. When a new UI building block is needed in more than one view, extract it into `primitives.rs` and document it in `docs/GPUI_PATTERNS.md`.

## Orchestration & Concurrency (`warmon-app`)

- **Isolate UI-latency paths from sequential network I/O**: Keep commands that block on upstream HTTP or process scans (`RefreshWorldState`, `SyncInventoryNow`, `RefreshCatalog`, Wiki scrapes) from head-of-line blocking UI-facing hydration (such as `EnsureIcons` or local cache reads). Route latency-sensitive lookups through a dedicated channel or spawned task.
- **Stream batch work incrementally**: When fetching multi-item batches (icons, market snapshots), flush resolved items incrementally on a count or short timer cadence so a single slow or 404 upstream URL cannot stall the rest of the batch.
- **Batch SQLite writes**: Group repeated per-item reads/updates (like icon LRU touches or bulk upserts) into a single transaction on the blocking pool instead of issuing per-item auto-commit statements on async worker threads.

## Data-Integrity & Failure-Path Review

- **Audit sibling and fallback paths symmetrically**: Whenever hardening a primary flow (inventory sync, config write, backup restore, catalog refresh), verify every fallback and sibling entry point that mutates the same state enforces the same invariants.
- **Coordinate transaction commits with mirrored state**: When SQLite state is mirrored into `watch` slices or disk files, serialize or revision-gate the mirror update with the commit so out-of-order tasks cannot resurrect evicted or rolled-back state.
- **Require hostile-input, recovery-failure, and positive-control tests**: For validation, persistence, and restore changes, test malformed non-empty payloads (e.g., `[{}]`, invalid ObjectIds) and failures *during* rollback/recovery, alongside a positive control proving valid inputs still pass.

## Module Structure

- **Extract cohesive submodules over growing monoliths**: `crates/warmon-app/src/lib.rs` and `crates/warmon-ui/src/shell.rs` are already large. Place new subsystems (workers, logging, importers, view helpers) in focused submodules and keep `lib.rs` / `shell.rs` as wiring.

## Privacy & Logging

- **Scrub all persisted diagnostics**: Route file logs, crash/diagnostic bundles, and replay outputs through `PrivacyScrubber` (`warmon-domain`, using `scrub_json` for structured JSON). Log counts, durations, and sanitized paths—never raw `accountId`, `nonce`, auth tokens, squadmate IGNs, or webhook URLs.

## UI & Iconography (`warmon-ui` / `warmon-network`)

- **Official Warframe iconography & GPUI idioms**: Enforce the two-tier icon mapping in `.agents/rules/official-warframe-icons.md` (`ADR-0007`), the top-level **UI Consistency & Reusable Primitives** directive in `docs/STYLE_GUIDE.md`, and the primitive catalog / overlay / virtualization conventions in `docs/GPUI_PATTERNS.md` (Orokin visual grammar using `WarMonTheme` color and radius tokens, centered modals, overlaid popovers with outside-click backdrop and zero layout shift).

## Domain Classifiers & Telemetry (`warmon-domain` / `warmon-platform`)

- **Verify catalog & inventory classifiers against live `cache.db`**: Check real `catalog_items` categories, internal path prefixes (e.g., resources under `/KubrowPet/`, exalted weapons under `/Powersuits/`, non-mastery modular sub-parts), and concept-specific variant/artwork rows (e.g., `LIKE '%incarnon%'` finding `IncarnonAdapters` rather than stopping at exact base-weapon lookups) so synthetic unit tests do not mask leaks or miss dedicated official artwork on live DE exports.
- **Verify telemetry parsers & log locators against live `EE.log` / `PROTON_LOG` captures**: Cover multi-speaker/group variants (e.g. `Hex` group chat member handles), versioned Proton log filenames (`steam-230410*.log`), and mid-session bootstrap attach when WarMon starts while Warframe is already in a dialogue or run.

## Testing

- **Keep tests deterministic and offline**: Use `tempfile`, in-memory SQLite, and loopback `tokio::net::TcpListener` mocks rather than live upstream endpoints so CI stays tight and flake-free.
