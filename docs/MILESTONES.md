# WarMon — Implementation Milestone Plan (`M0`–`M6`)

This plan sequences the locked WarMon specification ([SPEC.md](./SPEC.md)) into **7 ordered, independently verifiable vertical milestones (`M0`–`M6`)**, decomposed into **PR-sized sub-slices (`Mx.y`)** scoped cleanly for focused coding sessions.

## Execution Rules & Parity Policy

1. **Vertical Slices with Zero Stubbed Overlays:** **M3** (`warframe.market`, trading, Rivens) intentionally precedes **M4** (OCR, live overlays, Relics) so that every live **Overlay Role** ships on day one with live pricing, ownership badges, Riven grades, and Trade `+Rep` / **Order Match** actions.
2. **Continuous Windows + Linux CI Parity:** Every PR across **M0–M6** must pass all blocking GitHub Actions jobs on **both** `windows-latest` and `ubuntu-latest`:
   - `headless-check`: `cargo xtask check` (`fmt`, `clippy`, `check-deps` DAG & `unsafe` guard, `cargo deny`, `cargo test-headless`).
   - `ui-check`: `warmon-ui` compile/clippy, `build.rs` Fluent `.ftl` validation, pure UI unit tests, non-GPU `#[gpui::test]` store tests, plus Linux `--no-default-features` verifying `linux-pipewire` optionality.
   - `ocr-golden` *(active from M4.1 onward)*: `cargo xtask fetch-ocr-assets` + `cargo xtask test-ocr` on both Windows (with WinRT ensemble) and Linux.
3. **Lockstep Platform Adapters:** When a milestone introduces a `warmon-platform` or `warmon-ui::platform_window` trait, implement both the Windows and Linux adapters in that same milestone (never deferring Linux to a late porting phase).
4. **Live-Game Manual Gates:** Execute the Windows live-game checklist in [VERIFICATION_CHECKLIST.md](./VERIFICATION_CHECKLIST.md) at the end of **M1–M6**, and the Linux live-desktop (Wayland/X11/GNOME + Proton) checklist at **M4** and **M6**.
5. **Dev vs. Release Asset Handling:** Dev builds boot cleanly without `.cache/seed/seed-baseline.zst` or `.cache/ocr-assets/` (degrading gracefully to live sync / `Overlay Health` hint pointing to `cargo xtask stage-assets`). Release assembly hard-fails on missing or mismatched SHA-256 assets.

---

## Milestone Overview & Dependency Graph

```text
M0 (Scaffold, xtask, CI, Asset Pipeline, Minimal GPUI Boot)
 └─► M1 (Domain Core, Dual SQLite, Direct Catalog/World Sync, GPUI Shell + World + Wiki + Setup)
      └─► M2 (Telemetry Pipeline, InventorySource, Post-EOM Diff + Inventory/Foundry/Mastery/Syndicates/Missions)
           └─► M3 (WFM v2/v1 + WfmSocket, Bulk Sell + Market/Market Analysis/Stats/Rivens)
                └─► M4 (Apache-2.0 OCR, 4-Tier Capture, 6 Live Overlays, Hotkeys + Relics)
                     └─► M5 (Run Analysis Arbi/PT + PNG Cards, Notifications/Audio/Webhooks + Dashboard/Workspaces/Popouts)
                          └─► M6 (Staged Imports/Rollback, Privacy Hardening, Backups, Parity Sign-Off & Prototype Retirement)
```

---

## M0 — Workspace Scaffold, Tooling, CI & Asset Pipeline

**Goal:** Establish the 7-crate DAG, strict lint/license/dependency guards, `xtask` CLI, blocking Windows+Linux CI matrix, offline seed builder, and a minimal booting `warmon` GPUI binary with pre-GPUI CLI dispatch.

### Sub-Slices
- **`M0.1` — Cargo Workspace, Lints, Style Guide & Minimal Booting Shell**
  - **Crates:** Root `Cargo.toml`, `.cargo/config.toml`, `rustfmt.toml`, `deny.toml`, `renovate.json`, `docs/STYLE_GUIDE.md`, skeleton crates `crates/warmon-{domain,storage,network,ocr,platform,app,ui}`, `xtask`.
  - **Specs:** [01-workspace-architecture.md](./spec/01-workspace-architecture.md), [ADR-0001](./adr/0001-workspace-crate-architecture-and-headless-seam.md).
  - **Deliverables:** `edition = "2024"`, `rust-version = "1.100"`, centralized `[workspace.dependencies]` (pinning `gpui = "0.3.0"`, `gpui_platform = "0.3.0"`, `gpui-kit >= 8ee238fc`, unified `windows` version), `[workspace.lints]` (`unsafe_code = "deny"`, `clippy.unwrap_used = "deny"`), `cargo test-headless` alias, pre-GPUI CLI argument parser (`--data-dir`, `--safe-mode`, `warmon trigger`, `warmon replay`), profile-scoped single-instance IPC lock, and a minimal GPUI window opening with `QuitMode::Explicit`.
- **`M0.2` — `xtask` Guards, Asset Staging (`fetch-ocr-assets`, `build-seed`, `stage-assets`) & GitHub Actions CI**
  - **Crates:** `xtask`, `.github/workflows/ci.yml`, `.github/workflows/upstream-canary.yml`, `tests/fixtures/seed/`.
  - **Specs:** [03-standalone-sync-and-wfm.md](./spec/03-standalone-sync-and-wfm.md), [12-testing-and-verification.md](./spec/12-testing-and-verification.md), [SPEC.md §3](./SPEC.md#3-asset-seed--binary-packaging-policy-xtask).
  - **Deliverables:** `cargo xtask check` (`fmt`, `clippy`, `check-deps` verifying zero `gpui*` outside `warmon-ui` & audited `unsafe` submodules, `cargo deny`, `cargo test-headless`), `cargo xtask fetch-ocr-assets` (SHA-256 verified for Windows + Linux ORT v1.24.3+ and Apache-2.0 models), `cargo xtask build-seed` (zstd offline baseline + sanity floors), `cargo xtask stage-assets`, `cargo xtask check-upstream-schemas`, minimal synthetic test seed in `tests/fixtures/seed/`, and blocking Windows+Linux CI (`headless-check`, `ui-check`).

### M0 Exit Gate
- `cargo xtask check` and `ui-check` pass green on both `windows-latest` and `ubuntu-latest`.
- `cargo run` launches the empty GPUI shell on Windows and exits cleanly; second launch focuses the first instance; `--data-dir <alt>` runs concurrently.

---

## M1 — Core Domain, Dual SQLite, Direct Catalog Sync & Walking-Skeleton App

**Goal:** Deliver the first genuinely useful standalone Warframe companion — offline-capable dual SQLite storage, direct catalog & **World State** sync, reactive `UiStore` + `ClockSlice`, native TOML themes, compile-time Fluent i18n, and working `Setup`, `Settings` (core), `World`, and offline `Wiki` views.

### Sub-Slices
- **`M1.1` — Core Domain Types & Dual SQLite Storage (`user.db` + `cache.db` + `FTS5`)**
  - **Crates:** `warmon-domain`, `warmon-storage`.
  - **Specs:** [02-domain-and-storage.md](./spec/02-domain-and-storage.md), [GLOSSARY.md](../GLOSSARY.md), [ADR-0003](./adr/0003-dual-sqlite-storage-and-persistence-boundary.md).
  - **Deliverables:** Normalized `Internal Path`, lowercase `Market Slug`, non-null `Market Variant`, `user.db` initial migration (`0001_init.sql`) with pre-migration backup mechanism, `cache.db` wipe-and-rebuild schema + `catalog_search_fts` / `drops_search_fts`, WAL/reader-pool wrapper, atomic TOML config loaders (`config.toml`, `overlay.toml`, `workspaces.toml`), and synthetic seed hydrator.
- **`M1.2` — Direct Catalog Sync, `WorldStateClient`, Icon Cache & `warmon-app` `AppHandle`**
  - **Crates:** `warmon-network`, `warmon-app`, `warmon-domain`.
  - **Specs:** [03-standalone-sync-and-wfm.md](./spec/03-standalone-sync-and-wfm.md), [ADR-0004](./adr/0004-standalone-sync-hybrid-wfm-client-and-rate-budget.md).
  - **Deliverables:** Shared `Clock` trait (`SystemClock` / `FakeClock`), `CatalogSyncClient` (DE Public Export LZMA `[5..13]` patch + control-char scrub, WFCD drops/relics vaulted-flag patch, `browse.wf/arbys.txt`, Wiki raw Coda/Tenet/Nightwave), `WorldStateClient` (DE primary + `warframestat.us` fallback + pure-math timers + `baro_visits` accrual + activity-aware `60 s`/`5 min`/`0` cadence), direct 3-tier `Internal Path` icon cache (`256 MiB` LRU), `NetworkHealth`, and `warmon-app` Tokio runtime + 3-primitive `AppHandle`.
- **`M1.3` — GPUI App Shell, Reactive `UiStore`, TOML Theming, Compile-Time Fluent i18n & Shared Components**
  - **Crates:** `warmon-ui`.
  - **Specs:** [06-app-shell-theming-and-i18n.md](./spec/06-app-shell-theming-and-i18n.md), [ADR-0006](./adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md).
  - **Deliverables:** Custom titlebar (health pill, `Ctrl+K` Command Palette, bell stub), collapsible/reorderable sidebar, typed `Route` history (`Alt+Left`/`Alt+Right`), lazy-mount/retain view host, unified `Root` `Sheet`/`Dialog` host, `UiStore` 8 slices + demand-driven 1 s `ClockSlice`, 4 built-in theme presets + sparse `themes/*.toml` hot-reload + WCAG AA contrast math, `build.rs` compile-time `locales/en-US/*.ftl` generator, `WarMonImageCache` (`512`/`128 MiB` LRU), virtualized `DataTable`/`CardGrid`/chart wrappers, and `tray-icon`/`ksni` startup lifecycle.
- **`M1.4` — `Setup` Wizard, Core `Settings`, `World` & Offline `Wiki` Views**
  - **Crates:** `warmon-domain`, `warmon-app`, `warmon-ui`.
  - **Specs:** [10-views-market-stats-wiki.md §4](./spec/10-views-market-stats-wiki.md#4-wiki-routewiki), [11-views-liveops-runs-settings.md §2, §6, §7](./spec/11-views-liveops-runs-settings.md).
  - **Deliverables:** Full 4-tab `World` (`World` 14 sections, `Arbis` 1-year schedule, `Dailies` UTC checklist, `Baro` local historical planner), 3-mode offline `FTS5` `Wiki` (`Item`/`Place`/`Enemy` + `ItemDetail`/`RelicDetail`/`EnemyDetail` Sheets + **Active Now** bounty links), `Setup` 4-step wizard, and `Settings` (`General`, `Appearance`, `About` System Health).

### M1 Exit Gate
- Headless local HTTP mock tests cover DE LZMA patching, WFCD vaulted fixes, World State fallback, and `cache.db` wipe-and-rebuild; `#[gpui::test]` verifies `UiStore` slice isolation and `ClockSlice` ref-counting; `build.rs` verifies `.ftl` key parity.
- **Windows Live Smoke ([VERIFICATION_CHECKLIST.md §M1](./VERIFICATION_CHECKLIST.md#m1--walking-skeleton-catalog-world--wiki)):** App boots cold offline from seed, hot-updates catalog/World State, switches themes/scales live, and searches Wiki offline at 60+ fps.

---

## M2 — Read-Only Telemetry, Inventory Acquisition & Progression Views

**Goal:** Bring up native read-only Windows/Linux telemetry and inventory acquisition (`LiveMemory`, `InventoryFile`, `AlecaFrame` AES-128-CBC), deterministic scenario replay (`warmon replay`), post-EOM mission diffing, and the 5 progression views (`Inventory`, `Foundry`, `Mastery`, `Syndicates`, `Missions`).

### Sub-Slices
- **`M2.1` — Platform Telemetry/Memory/Secret Adapters & Pure `TelemetryReducer`**
  - **Crates:** `warmon-platform`, `warmon-domain`, `warmon-app`, `warmon-ui` (CLI `warmon replay`).
  - **Specs:** [04-inventory-and-telemetry.md](./spec/04-inventory-and-telemetry.md), [12-testing-and-verification.md §1](./spec/12-testing-and-verification.md#1-deterministic-clock-seam-scenario-replay-fixtures--property-tests), [ADR-0002](./adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md).
  - **Deliverables:** Windows (`EnumProcesses`, `DBWIN_BUFFER` two-phase priority thread, `VirtualQueryEx`/`K32QueryWorkingSetEx` resident-first `GameMemoryReader`, Credential Manager `SecretStore`) and Linux (`/proc/<pid>/comm`, `PROTON_LOG=1` Wine-truncation drop, `/proc/<pid>/mem` bounded reader, Secret Service `SecretStore`) adapters + `test-support` fakes; `LogFileWatcher` (`EE.log` bootstrap + EOF seek + `EE.cfg` `FlashDrawScale`); pure `TelemetryReducer` (all 5 `GameEvent` groups); `TelemetryHealth`; `insta` scenario replay fixtures; and pre-GPUI `warmon replay` CLI.
- **`M2.2` — `InventorySource` Ingestion, `WarframeApiClient`, Post-EOM Heap Diffing & Core Progression Algorithms**
  - **Crates:** `warmon-domain`, `warmon-network`, `warmon-storage`, `warmon-app`.
  - **Specs:** [04-inventory-and-telemetry.md §1](./spec/04-inventory-and-telemetry.md#1-read-only-inventory-acquisition-inventorysource), [07-import-export-and-privacy.md §1](./spec/07-import-export-and-privacy.md#1-inventory-imports-inventoryjson--alecaframe-lastdatadat-and-lossless-export), [09-views-progression.md](./spec/09-views-progression.md).
  - **Deliverables:** Unified `50 MiB` inventory decoder (AES-128-CBC `lastData.dat`, depth-6 envelope unwrap, account-mismatch & stale-snapshot guards, lossless token-level 64-bit export), `WarframeApiClient` (`inventory.php` polling/backoff + `getProfileViewingData.php`), post-EOM resident heap diffing + `Approximate` fallback attribution, 8-rule `Safe-to-Sell` engine (+ `protect_leveled` & `proptest` invariants), depth-4 `Foundry Chain` backtracker, Mastery 8-tier Easy + DP Relic Roadmap, and Syndicate days-to-goal / conflict solver.
- **`M2.3` — `Inventory` (with Embedded `Resources`), `Missions` & `Settings → Inventory` Views**
  - **Crates:** `warmon-app`, `warmon-ui`.
  - **Specs:** [09-views-progression.md §1, §6](./spec/09-views-progression.md), [11-views-liveops-runs-settings.md §4, §6](./spec/11-views-liveops-runs-settings.md).
  - **Deliverables:** 10-tab virtualized `Inventory` (`Grid`/`List`, 10 filters, 7 sorts, Value Strip, `Full Sets` / `Incomplete Sets` arbitrage, `Pets` genetics, `Safe-to-Sell` override popover, Named `Saved Selection`s), `Missions` (status strip, `Latest Mission` hero, `Period Totals`, expandable log), `Settings → Inventory` (`InventorySource` picker + live `TelemetryHealth`), and Windows-only `SetProcessMitigationPolicy` DLL-injection toggle.
- **`M2.4` — `Foundry`, `Mastery` & `Syndicates` Views**
  - **Crates:** `warmon-app`, `warmon-ui`.
  - **Specs:** [09-views-progression.md §2, §3](./spec/09-views-progression.md), [11-views-liveops-runs-settings.md §3](./spec/11-views-liveops-runs-settings.md#3-syndicates-routesyndicates).
  - **Deliverables:** `Foundry` (1 s `ClockSlice` countdowns, `Ready (Chain)` badge, `Hide Claimable`, base-Warframe Helminth filter, `1..=99` shared-pool Pinned Blueprints, recursive Crafting Tree in `ItemDetail` Sheet), `Mastery` (Claimable MR projection, Breakdown, Archon Shards, `Collection`/`Incomplete Sets`, `Roadmap`, `Planned`, `Codex`, Circuit-aware `Incarnon`), and `Syndicates` (3 groups, negative-rank sacrifices, `"Already paid"` toggles, sticky totals sidebar with banked-token toggle and Ally/Conflict warnings).

### M2 Exit Gate
- `insta` replay fixtures verify DBWIN/Proton/bare-`\r` trade parsing and `proptest` passes `Safe-to-Sell` invariants; wired headless E2E verifies `LiveMemory` post-EOM diff → `Mission Run`.
- **Windows Live Smoke ([VERIFICATION_CHECKLIST.md §M2](./VERIFICATION_CHECKLIST.md#m2--telemetry-inventory--progression)):** Live `DBWIN_BUFFER` + `LiveMemory` resident-first token scan + post-EOM diff over live Warframe populate `Inventory`, `Foundry`, `Mastery`, `Syndicates`, and `Missions` cleanly.

---

## M3 — Standalone `warframe.market`, Live Trading & Economy Views

**Goal:** Deliver the complete standalone `warframe.market` v2/v1 + WebSocket client, 3-stage **Order Match**, crash-reconciled **Bulk Sell Workbench**, Riven 30-bit fingerprinting/grading, and the 4 economy/trading views (`Market`, `Market Analysis`, `Stats`, `Rivens`).

### Sub-Slices
- **`M3.1` — `WfmClient` (v2/v1 Hybrid Scheduler), `WfmSocket`, Auth/Turnstile & 3-Stage `Order Match`**
  - **Crates:** `warmon-network`, `warmon-domain`, `warmon-storage`, `warmon-app`.
  - **Specs:** [03-standalone-sync-and-wfm.md §2, §3](./spec/03-standalone-sync-and-wfm.md), [12-testing-and-verification.md §4](./spec/12-testing-and-verification.md#4-mocked-network-sqlite-upgradebackup--adversarial-securityprivacy-suites), [ADR-0004](./adr/0004-standalone-sync-hybrid-wfm-client-and-rate-budget.md).
  - **Deliverables:** `2.5 req/s` `P0–P3` single-flight scheduler (`burst 5`, `max 3` in-flight, global `429` gate), `12 req/min` Riven search sub-bucket, pure native auth + silent `Authorization` JWT rotation + manual browser-JWT Turnstile fallback, single persistent `WfmSocket` (Presence Hold, DMs, order invalidation), WFM quirk encapsulation, 3-stage `Trade` → **Order Match** engine, and local ephemeral HTTP + `tokio-tungstenite` WS mock tests.
- **`M3.2` — Shared `OrderBookPanel`, Crash-Reconciled `BulkSellWorkbench` & `Market` View**
  - **Crates:** `warmon-app`, `warmon-ui`.
  - **Specs:** [06-app-shell-theming-and-i18n.md §7](./spec/06-app-shell-theming-and-i18n.md#7-shared-high-density-components--keyboard-ergonomics-warmon-uicomponents), [09-views-progression.md §1](./spec/09-views-progression.md#1-inventory-view-including-embedded-resources--bulk-sell-workbench), [10-views-market-stats-wiki.md §1](./spec/10-views-market-stats-wiki.md#1-market-routemarket).
  - **Deliverables:** Shared `OrderBookPanel` (live Top-5 sell/buy, `Statistics` 48h/90d/All-Local tab, `/w` copy, quick order edit) wired into `Inventory`, `Market`, and `ItemDetail`; `BulkSellWorkbench` (`Update/Merge`, soft safety clamp, hidden drafts, logged-out preview, `in_flight` startup reconciliation); full 5-tab `Market` (`Browse` + Ayatan Endo/Plat, `Sell`/`Buy` with Red/Amber backing warnings, `Close 1 Trade`, self-excluding `Bulk Reprice`, cap-only `Sync Quantities`, `My Rivens`, `Alerts` rule builder + hit history); and titlebar presence pill.
- **`M3.3` — FIFO `Cost Lots`, `Market Analysis` & `Stats` Views**
  - **Crates:** `warmon-domain`, `warmon-app`, `warmon-ui`.
  - **Specs:** [10-views-market-stats-wiki.md §2, §3](./spec/10-views-market-stats-wiki.md).
  - **Deliverables:** Pure FIFO **Cost Lot** engine (Matched Flip P&L vs. Farmed/Unmatched sales, median-weighted multi-item allocation + `proptest` quantity/P&L conservation), `Market Analysis` (local-date buckets, **Market Pulse** + local movers, dual-lens **Worth Today**, Category Overrides, YoY, manual trades, `AnalysisRowEditor` with `FTS5` re-linking), and `Stats` (sync-upserted `daily_wealth_snapshots`, **Resource Picker**, gap-honest dual-series charts, anti-double-count `Daily Trades`, and `Personal` career stats + Loadout Showcase).
- **`M3.4` — Riven 30-Bit Fingerprinting, Grading & `Rivens` View**
  - **Crates:** `warmon-domain`, `warmon-app`, `warmon-ui`.
  - **Specs:** [09-views-progression.md §5](./spec/09-views-progression.md#5-rivens-view--rivendetail-sheet).
  - **Deliverables:** 30-bit fixed-point `Riven Fingerprint` decoder (`proptest` verified), `S..F` **Riven Grade**, 44bananas **Roll Tier** (`?` fallback), Endo dissolve formula, Jaccard similarity, `Rivens` view (`Unveiled` `Compact`/`Full` defaulting to best owned variant, `Veiled` challenge grouping, off-thread graded `Riven Finder` with `Endo/Plat` & explicit `Deep 6-Pass Scan`), and `RivenDetail` Sheet (`Rank 0..8` slider, variant switch, `Riven Contract` CRUD).

### M3 Exit Gate
- Mocked HTTP/WS tests cover every WFM rate-limit, rotation, Turnstile, reconnect, and quirk path; wired headless E2E verifies `BulkSellBatch` `in_flight` crash reconciliation and `TradeCompleted` → 3-stage `Order Match`.
- **Windows Live Smoke ([VERIFICATION_CHECKLIST.md §M3](./VERIFICATION_CHECKLIST.md#m3--wfm-market-stats--rivens)):** Native sign-in (or manual-JWT fallback), live `WfmSocket` presence hold, `OrderBookPanel` pricing, `BulkSellWorkbench` draft order, `Market Analysis` live trade capture, and `Rivens` grading work cleanly.

---

## M4 — Apache-2.0 OCR Engine, Live In-Game Overlays & `Relics` View

**Goal:** Deliver the 100% Apache-2.0 ONNX + Windows WinRT OCR stack with CI `ocr-golden` accuracy gates, 4-tier platform capture, `OverlayOrchestrator`, all 6 live **Overlay Roles** (Windows click-through + Linux 3-tier fallback), global hotkeys + `F7` **Interactive Unlock**, Settings Layout Studio, and the `Relics` view.

### Sub-Slices
- **`M4.1` — `warmon-ocr` Apache-2.0 Pipeline, WinRT Ensemble & `ocr-golden` CI Gate**
  - **Crates:** `warmon-ocr`, `warmon-platform` (`SystemOcr`), `xtask` (`test-ocr`), `tests/fixtures/ocr/`, `.github/workflows/ci.yml`.
  - **Specs:** [05-overlays-and-ocr.md §4](./spec/05-overlays-and-ocr.md#4-apache-20-ocr-engine-warmon-ocr--winrt-ensemble), [12-testing-and-verification.md §2](./spec/12-testing-and-verification.md#2-golden-ocr-corpus-onnx-asset-fetching--two-tier-ocr-gates).
  - **Deliverables:** Salvage `prototypes/08-ocr-capture` preprocessing/ONNX/WinRT logic into `warmon-ocr` (`ModelInference` & `PlatformOcr` seams) and `warmon-platform` (WinRT `OcrEngine` on Windows, no-op on Linux); commit sanitized `tests/fixtures/ocr/manifest.json` (`relic_rewards`, `relic_picker_era`, `riven_cards`); enable blocking Windows+Linux `ocr-golden` CI job (`100%` sign-strict Rivens, `>= 85%` raw / `100%` resolved Relic Rewards, `100%` Relic Era).
- **`M4.2` — 4-Tier Screen Capture, `GameWindowTracker` & Pure `OverlayOrchestrator`**
  - **Crates:** `warmon-platform`, `warmon-domain`, `warmon-app`.
  - **Specs:** [05-overlays-and-ocr.md §2, §3, §7](./spec/05-overlays-and-ocr.md), [ADR-0005](./adr/0005-overlay-orchestrator-structured-layout-and-tiered-fallback.md).
  - **Deliverables:** Windows (`PerMonitorV2` GDI `BitBlt` full & sub-region capture, `SetWinEventHook` + `500 ms` tracker) and Linux (4-tier capture: `ext_image_copy_capture_v1`, `zwlr_screencopy`, `ashpd`+`pipewire` gated by `linux-pipewire` with `restore_token` & 3-blank-frame recovery, `x11rb` SHM; 6-tier bounds locator) adapters; pure `OverlayOrchestrator` (modal exclusivity, generation-token cancellation, hide-before-capture handshake, all 6 role lifecycles, `insta` replay fixtures); `Overlay Health`.
- **`M4.3` — 6 Live GPUI `Overlay Role` Windows, Hotkeys, Linux 3-Tier Presentation & Layout Studio**
  - **Crates:** `warmon-ui`.
  - **Specs:** [05-overlays-and-ocr.md §1, §5, §6, §7](./spec/05-overlays-and-ocr.md), [11-views-liveops-runs-settings.md §6](./spec/11-views-liveops-runs-settings.md#6-settings-routesettings--category-).
  - **Deliverables:** Salvage `prototypes/07-gpui-overlay` Win32 hooks into `warmon-ui::platform_window`; implement `WaylandLayerShell`, `X11ManagedOverlay` (`XShape`), and GNOME `DegradedCompanion` (`Companion HUD`); lazy kept-warm windows for all 6 roles (`RelicRewards`, `RelicPlanner`, `RivenLeft`, `RivenRight`, `ArbiSummary`, `TradeNotification`); process/context-gated hotkeys (`global-hotkey`, Wayland `GlobalShortcuts`, `warmon trigger <action>` IPC); `F7` **Interactive Unlock**; and Settings → **Overlay** Placement & Layout Studio (`overlay.toml`) + Setup Step 3 PipeWire grant.
- **`M4.4` — `Relics` View & `Push to Overlay` Integration**
  - **Crates:** `warmon-domain`, `warmon-app`, `warmon-ui`.
  - **Specs:** [09-views-progression.md §4](./spec/09-views-progression.md#4-relics-view).
  - **Deliverables:** Shared `select_relic_planner_rows` engine, `1–4p` order-statistic Plat/Ducat EV & **Ducatonator** (Requiem `—` Ducats), `Resurgence (Varzia)` badge, per-card pinned qualities, `RelicDetail` Sheet, `Warm Owned Relic Prices`, and drift-aware `Push to Overlay`.

### M4 Exit Gate
- Blocking `ocr-golden` passes on both `windows-latest` and `ubuntu-latest`; wired headless E2E passes full `RelicRewardScreenOpened` → hide-before-capture → OCR → WFM `/top` → `OverlaySnapshot` and `TradeCompleted` → `TradeNotification` + `F9` `+rep`.
- **Windows & Linux Live Smoke ([VERIFICATION_CHECKLIST.md §M4](./VERIFICATION_CHECKLIST.md#m4--ocr-live-overlays-hotkeys--relics)):** All 6 overlays, `BitBlt` (zero yellow border), `F6`–`F9`, `Interactive Unlock`, and Linux Wayland/X11/GNOME + PipeWire/CLI-hotkey tiers verified live. Prototypes `07-gpui-overlay` and `08-ocr-capture` are eligible for deletion after M4 sign-off.

---

## M5 — Run Analysis, Notifications, Audio, Webhooks, Dashboard & Workspaces

**Goal:** Complete host-only Arbitration & Profit-Taker run analysis (including pure-Rust offscreen PNG summary cards), the full 6-source notification/audio/SSRF-safe webhook pipeline, `Dashboard`, `workspaces.toml`, and popout windows.

### Sub-Slices
- **`M5.1` — Arbitration & Profit-Taker Run Parsers, `.partial.log` Archiving, Offscreen `tiny-skia` PNG Cards & `Run Analysis` View**
  - **Crates:** `warmon-domain`, `warmon-storage`, `warmon-app`, `warmon-ui`.
  - **Specs:** [04-inventory-and-telemetry.md §3](./spec/04-inventory-and-telemetry.md#3-unified-game-telemetry-event-pipeline), [11-views-liveops-runs-settings.md §5](./spec/11-views-liveops-runs-settings.md#5-run-analysis-routerunanalysis--tab-run_id-node_filter-), [12-testing-and-verification.md §3](./spec/12-testing-and-verification.md#3-offscreen-png-summary-card-regression--warmon-ui-automated-scope).
  - **Deliverables:** Host-only `ArbiRunParser` (**Vitus Luck** quantiles + Abramowitz-Stegun `proptest` invariants) & 4-phase `ProfitTakerParser` (`bugged`, `host_migration`, `Flight Unreliable`), `.partial.log` crash salvage + `logs/runs/{arbi,pt}/<run_id>.log.gz` archiving, deterministic `tiny-skia` + embedded OFL-1.1 font PNG summary cards + golden regression tests (`tests/fixtures/goldens/cards/`), `Run Analysis` UI (`Arbitrations` w/ mission-diff `actual_vitus` auto-fill, interactive GPUI `canvas` minimap spawn overlay, 4-run compare; `Profit-Taker` w/ per-squad PBs & `Analytics` Sum of Best), and `ArbiSummary` overlay deep-link.
- **`M5.2` — `NotificationRouter`, Native WinRT/`zbus` Toasts, `rodio` Audio & SSRF-Safe `WebhookClient`**
  - **Crates:** `warmon-domain`, `warmon-platform`, `warmon-network`, `warmon-app`.
  - **Specs:** [08-notifications-audio-and-webhooks.md](./spec/08-notifications-audio-and-webhooks.md), [12-testing-and-verification.md §1, §4](./spec/12-testing-and-verification.md).
  - **Deliverables:** Pure `NotificationRouter` (`insta` fixtures for Quiet Hours, `> 3` burst batching, focus/overlay dedup, Quick Snooze, `1.5 s` audio cooldown), Windows WinRT + COM `.lnk` AUMID (`WarMon.Desktop`) & Linux `zbus` `org.freedesktop.Notifications`, lazy `rodio` `AudioPlayer` (Built-in / Custom `<= 5 MiB` / OS System + silent toast pairing), `WebhookClient` (up to 5 keyring-only targets, DNS-pinned zero-redirect SSRF defense, `allowed_mentions` lock, `32`-item queue, 5-strike circuit breaker), and `NotificationHealth`.
- **`M5.3` — Notification History Bell, `Settings → Notifications`, `Dashboard`, `workspaces.toml` & Popouts**
  - **Crates:** `warmon-app`, `warmon-ui`.
  - **Specs:** [06-app-shell-theming-and-i18n.md §1, §4](./spec/06-app-shell-theming-and-i18n.md), [08-notifications-audio-and-webhooks.md §7](./spec/08-notifications-audio-and-webhooks.md#7-in-app-notification-history-click-to-act-deep-links--notificationhealth), [11-views-liveops-runs-settings.md §1, §6](./spec/11-views-liveops-runs-settings.md).
  - **Deliverables:** Filtered 500-entry **Notification History** bell popover with click-to-act deep links & Quick Snooze, full `Settings → Notifications` (including test triggers), 10-widget `Dashboard` (auto-hiding unconfigured sources, widget-local filters, `ClockSlice` & World State ref-counting), implicit `Default` + 20 named **Workspaces** in `workspaces.toml`, and all whole-view (`720×520`) & curated section (`360×280`) popout windows with monitor-clamped bounds and platform-honest pinning.

### M5 Exit Gate
- Headless golden PNG summary card tests pass identically on Windows + Linux; adversarial webhook SSRF / TOCTOU DNS-rebinding / `@everyone` tests pass.
- **Windows Live Smoke ([VERIFICATION_CHECKLIST.md §M5](./VERIFICATION_CHECKLIST.md#m5--run-analysis-notifications-audio-webhooks--workspaces)):** Native WinRT AUMID toast activation, `rodio` chime with silent toast, real Discord test webhook, live host run PNG export, and popout/workspace switching verified.

---

## M6 — Imports/Exports, Privacy Hardening, Parity Polish & Prototype Retirement

**Goal:** Deliver the complete staged import/rollback, redacted export, verified `.zip` **User Backup** / restore, always-on `tracing` scrubber & **Diagnostic Bundle**, adversarial security/migration test matrices, and final Windows + Linux release parity sign-off.

### Sub-Slices
- **`M6.1` — Two-Phase Staged Imports (`Import Batch` + Rollback) & Streaming `256 MiB` `EE.log` Importer**
  - **Crates:** `warmon-domain`, `warmon-storage`, `warmon-app`, `warmon-ui`.
  - **Specs:** [07-import-export-and-privacy.md §2, §3](./spec/07-import-export-and-privacy.md).
  - **Deliverables:** GDPR heuristic CSV/JSON parser (column-wide `MDY`/`DMY` inference + preview toggle), legacy AlecaFrame trade/stats importers, `Stage → Preview → Commit` UI (problems-first preview table), 2-layer dedup (`SHA-256` `source_record_id` + `±24 h` 1:1 live overlap), `import_batches` rollback preserving `edited_at_ms IS NOT NULL` trades, and streaming `256 MiB` `.log`/`.log.gz` gzip-bomb-safe `EE.log` run importer.
- **`M6.2` — Hardened Exports, Verified `.zip` `User Backup` / Restore, `tracing` Scrubber & `Diagnostic Bundle`**
  - **Crates:** `warmon-domain`, `warmon-storage`, `warmon-app`, `warmon-ui`.
  - **Specs:** [07-import-export-and-privacy.md §4, §5](./spec/07-import-export-and-privacy.md).
  - **Deliverables:** RFC-4180 + formula-injection-neutralized CSV/JSON exporters (`include_partner_names = false` default), `2 MiB` validated customization JSON import/export (` (Imported)` collision suffix), SQLite Online Backup `.zip` **User Backup** & verified restore (`PRAGMA quick_check`, schema-version check, zip-slip/symlink rejection, `user.db.bak-pre-restore`), always-on `tracing` secret/path scrubber, default-sanitized raw run-log export, shareable **Diagnostic Bundle** `.zip`, ROI-only 20-capture OCR debug auto-purge, and Settings `Clear Caches` / `Purge OCR Debug` / `Factory Reset`.
- **`M6.3` — Frozen-DB Migration & Adversarial Security Suites, Release Asset Gate & Prototype Retirement**
  - **Crates:** All crates, `xtask`, `tests/fixtures/`.
  - **Specs:** [12-testing-and-verification.md §4, §5](./spec/12-testing-and-verification.md), [SPEC.md §3, §4](./SPEC.md).
  - **Deliverables:** Frozen historical `user.db` sequential migration tests, adversarial CSV/gzip-bomb/privacy-scrubber/zero-PII-fixture test suites, release-build hard-fail asset verification via `cargo xtask stage-assets`, complete Windows + Linux sign-off on [VERIFICATION_CHECKLIST.md](./VERIFICATION_CHECKLIST.md), and deletion of the retired `.scratch/` archive.

### M6 Exit Gate (Feature Parity Complete)
- 100% green blocking CI (`headless-check`, `ui-check`, `ocr-golden`) on both `windows-latest` and `ubuntu-latest`, plus passing manual run of `cargo xtask check-upstream-schemas`.
- All items in [VERIFICATION_CHECKLIST.md](./VERIFICATION_CHECKLIST.md) signed off on both **Windows** and **Linux**.
- Release build packages cleanly with SHA-256-verified `seed-baseline.zst`, Apache-2.0 ONNX models, and platform CPU ORT dylibs; zero `AGPL`/`GPL` dependencies reported by `cargo deny`.
