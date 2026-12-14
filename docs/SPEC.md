# WarMon — Master Architecture & Feature Specification

**WarMon** is a standalone, clean-room Rust/GPUI desktop companion application for Warframe targeting **Windows** and **Linux** with full feature parity across all 17 views, 6 live in-game **Overlay Roles**, Apache-2.0 ONNX + WinRT OCR scanners, read-only `EE.log`/inventory sync, direct `warframe.market` v2/v1 + WebSocket trading, and native desktop notifications/audio/webhooks.

This document is the canonical entry point for implementation. All architectural decisions, domain terms, module seams, schemas, view behaviors, and test gates are locked in the Git-tracked documents indexed below; no implementation session should depend on `.scratch/`.

---

## 1. Non-Negotiable Architectural Invariants

1. **Strict 7-Crate Unidirectional DAG & Headless Guarantee:** `warmon-domain` has zero IO, async, OS, or GPU dependencies. `gpui`, `gpui_platform`, and `gpui-kit` are confined strictly to `warmon-ui` and enforced automatically via `cargo xtask check-deps` ([ADR-0001](./adr/0001-workspace-crate-architecture-and-headless-seam.md)).
2. **Read-Only Game Safety Boundary:** Zero DLL injection, zero `WriteProcessMemory`, zero `ptrace(PTRACE_ATTACH)`, zero game-file writes, and zero bundled external helper binaries (`warframe-api-helper.exe` is dropped). Live memory reading is strictly opt-in (`InventorySource::None` default) with RAM-only PID-scoped `nonce` caching ([ADR-0002](./adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md)).
3. **100% Standalone Client-Only Networking:** No hosted backend or caching Worker. All upstream requests hit DE Public Export, WFCD, `browse.wf`, `wiki.warframe.com`, and `warframe.market` directly through a single preemptive `2.5 req/s` `P0–P3` scheduler (`12 req/min` Riven sub-bucket, global `429` gate) with zero WebView dependencies ([ADR-0004](./adr/0004-standalone-sync-hybrid-wfm-client-and-rate-budget.md)).
4. **Dual-SQLite + Keyring Persistence Boundary:** Irreplaceable single-account data and locally accrued history (`>90d` prices, `baro_visits`, unbounded Trade Ledger, runs, Bulk Sell journal) live in `user.db`; 100% wipe-and-rebuildable upstream caches and `FTS5` search live in `cache.db`; secrets (WFM JWT, webhook URLs) live exclusively in OS keyring (`SecretStore`) ([ADR-0003](./adr/0003-dual-sqlite-storage-and-persistence-boundary.md)).
5. **100% Permissive/Apache-2.0 Licensing:** Zero `AGPL`/`GPL` crates or ONNX models (enforced by `cargo deny`). This covers WarMon's own code and assets; Warframe interface art (fetched or the bundled **Sidebar** nav icons, [ADR-0007](./adr/0007-bundled-wfhelper-sidebar-nav-icons.md)) is credited fan content owned by Digital Extremes and is never relicensed. OCR uses Apache-2.0 `en_PP-OCRv3_det` (`2.31 MiB`) + `en_PP-OCRv4_mobile_rec` (`7.33 MiB`) via `ort` (`load-dynamic`) + official Microsoft CPU ORT dylibs, paired with in-process WinRT `OcrEngine` on Windows ([05-overlays-and-ocr.md](./spec/05-overlays-and-ocr.md)).
6. **Pure Clock-Parameterized Reducers:** `TelemetryReducer`, `OverlayOrchestrator`, and `NotificationRouter` live in `warmon-domain` as pure deadline-driven state machines (`step(input) -> (effects, next_deadline_ms)`), guaranteeing deterministic headless replay ([12-testing-and-verification.md](./spec/12-testing-and-verification.md)).
7. **Always-On Privacy & Security Hardening:** Mandatory runtime `tracing` secret/path scrubbing before disk write, DNS-pinned zero-redirect webhook SSRF defense, RFC-4180 CSV formula-injection neutralization, partner-redacted-by-default trade exports, and ROI-only 20-capture OCR debug ring buffers ([07-import-export-and-privacy.md](./spec/07-import-export-and-privacy.md), [08-notifications-audio-and-webhooks.md](./spec/08-notifications-audio-and-webhooks.md)).

---

## 2. Canonical Document Index

### Ubiquitous Language & Execution Plan
- **[GLOSSARY.md](../GLOSSARY.md)** — Canonical domain vocabulary and banned synonyms (zero implementation details).
- **[MILESTONES.md](./MILESTONES.md)** — Ordered 7-milestone (`M0`–`M6`) vertical-slice implementation plan with PR-sized sub-slices (`Mx.y`) and exit gates.
- **[VERIFICATION_CHECKLIST.md](./VERIFICATION_CHECKLIST.md)** — Milestone-gated live-game manual smoke verification for Windows (`M1`–`M6`) and Linux (`M4`, `M6`).
- `docs/STYLE_GUIDE.md` *(created in Milestone M0.1)* — Rust workspace style, deep-module rules, `// SAFETY:` comments, tracing, and GPUI conventions.

### Architecture Decision Records (`docs/adr/`)
| ADR | Decision |
| --- | --- |
| [ADR-0001](./adr/0001-workspace-crate-architecture-and-headless-seam.md) | 7-crate workspace DAG, Tokio-to-GPUI `AppHandle`, and headless compilation/test guarantee |
| [ADR-0002](./adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md) | Native Rust read-only `GameMemoryReader`, opt-in `InventorySource`, and pure `TelemetryReducer` |
| [ADR-0003](./adr/0003-dual-sqlite-storage-and-persistence-boundary.md) | Dual SQLite (`user.db` + `cache.db` WAL) and four-way SQLite / TOML / Blob / Keyring boundary |
| [ADR-0004](./adr/0004-standalone-sync-hybrid-wfm-client-and-rate-budget.md) | Offline baseline seed, direct upstream sync, hybrid WFM v2/v1 + `WfmSocket`, and `2.5 req/s` budget |
| [ADR-0005](./adr/0005-overlay-orchestrator-structured-layout-and-tiered-fallback.md) | Pure `OverlayOrchestrator`, 6 `Overlay Role`s, structured `overlay.toml`, and 3-tier Linux fallback |
| [ADR-0006](./adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md) | Reactive `UiStore` + `ClockSlice`, two-layer sparse TOML theming, and compile-time Fluent i18n |
| [ADR-0007](./adr/0007-bundled-wfhelper-sidebar-nav-icons.md) | Bundle WFHelper's **Sidebar** nav icons (third-party Warframe art) instead of fetching them at runtime |

### Subsystem Specifications (`docs/spec/`)
| # | Spec | Primary Crates |
| --- | --- | --- |
| 01 | [Workspace Architecture, Crate Seams & Headless Guarantee](./spec/01-workspace-architecture.md) | All crates, `xtask` |
| 02 | [Core Domain Model & Embedded SQLite Schema](./spec/02-domain-and-storage.md) | `warmon-domain`, `warmon-storage` |
| 03 | [Standalone Data Sync, Local Caching & `warframe.market` Client](./spec/03-standalone-sync-and-wfm.md) | `warmon-network`, `warmon-storage`, `warmon-app` |
| 04 | [Read-Only Inventory Acquisition & Game Telemetry Event Pipeline](./spec/04-inventory-and-telemetry.md) | `warmon-platform`, `warmon-domain`, `warmon-app` |
| 05 | [Live Overlay Orchestration, Apache-2.0 OCR Engine & Platform Capture](./spec/05-overlays-and-ocr.md) | `warmon-ocr`, `warmon-platform`, `warmon-domain`, `warmon-ui` |
| 06 | [GPUI Main App Shell, 17-View Navigation, Theming & Fluent i18n](./spec/06-app-shell-theming-and-i18n.md) | `warmon-ui`, `warmon-app` |
| 07 | [Import, Export, Backup & Privacy Workflows](./spec/07-import-export-and-privacy.md) | `warmon-domain`, `warmon-storage`, `warmon-app`, `warmon-ui` |
| 08 | [Desktop Notifications, Audio Alerts, Webhooks & Quiet Hours](./spec/08-notifications-audio-and-webhooks.md) | `warmon-domain`, `warmon-platform`, `warmon-network`, `warmon-app` |
| 09 | [Views Spec: Inventory, Foundry, Mastery, Relics & Rivens](./spec/09-views-progression.md) | `warmon-domain`, `warmon-app`, `warmon-ui` |
| 10 | [Views Spec: Market, Market Analysis, Stats & Wiki](./spec/10-views-market-stats-wiki.md) | `warmon-domain`, `warmon-app`, `warmon-ui` |
| 11 | [Views Spec: Dashboard, World, Syndicates, Missions, Run Analysis, Settings & Setup](./spec/11-views-liveops-runs-settings.md) | `warmon-domain`, `warmon-app`, `warmon-ui` |
| 12 | [Testing, Fixture Replay & CI Verification Harness](./spec/12-testing-and-verification.md) | All crates, `xtask`, `.github/workflows/` |

---

## 3. Asset, Seed & Binary Packaging Policy (`xtask`)

WarMon commits **zero multi-MiB binary blobs** and uses **zero Git LFS**:

| Asset Class | Storage Location | Committed in Git? | Behavior When Missing |
| --- | --- | --- | --- |
| App icon, category SVG fallbacks, OFL-1.1 font pair (`Inter` + `JetBrains Mono`), built-in alert chimes, `locales/en-US/*.ftl`, static small metadata (`petTraits.json`, `dojoResearch.json`, `codexScanRequirements.json`, community Arbi tiers) | `assets/`, `crates/warmon-ui/locales/` | **Yes** (embedded via `include_bytes!` / `rust-embed`) | Compile-time error |
| **Sidebar** nav icons (11 copied from WFHelper v2.1.1 + `dashboard.png` and `wiki.png` from `browse.wf`; Warframe artwork © Digital Extremes, credited fan use, provenance in `NOTICE.md`, [ADR-0007](./adr/0007-bundled-wfhelper-sidebar-nav-icons.md)) — 13 PNG icons pre-scaled to 48x48, ~29 KiB | `crates/warmon-ui/assets/nav/` | **Yes** (embedded via `include_bytes!` in `WarMonAssets`) | Compile-time error |
| Minimal synthetic catalog/relic/Baro seed + sanitized ROI OCR fixtures + scenario fixtures + golden summary card PNGs | `tests/fixtures/` | **Yes** (compact, zero-PII verified) | Test failure |
| Release-time offline catalog/Baro baseline (`seed-baseline.zst`, ~2–5 MiB) | `.cache/seed/seed-baseline.zst` (built by `cargo xtask build-seed`) | **No** (gitignored) | **Dev:** graceful fallback to live upstream sync (or synthetic seed offline). **Release:** hard-fail with SHA-256 verification. |
| Apache-2.0 ONNX models (`en_PP-OCRv3_det_infer.onnx`, `en_PP-OCRv4_mobile_rec.onnx` + dict) & Microsoft CPU ORT dylib (`onnxruntime.dll` / `libonnxruntime.so`) | `.cache/ocr-assets/` (fetched by `cargo xtask fetch-ocr-assets`) | **No** (gitignored) | **Dev:** graceful degradation (ONNX OCR disabled; `Overlay Health` banner directs to `cargo xtask stage-assets`). **Release:** hard-fail with SHA-256 verification. |

Single local bootstrap command for developers and release packaging: **`cargo xtask stage-assets`** (runs `fetch-ocr-assets` + `build-seed` and writes a verified manifest).

---

## 4. Prototype Salvage & Retirement Map

Two throwaway verification prototypes currently exist in the gitignored local archive (`.scratch/wfhelper-gpui-rewrite/prototypes/`). Each proved critical platform assumptions before implementation starts and should be salvaged cleanly into production crates and then retired:

| Throwaway Prototype | Proven Code, Constants & Assets to Salvage | Target Crate & Milestone | Retirement Gate |
| --- | --- | --- | --- |
| `prototypes/07-gpui-overlay` (`gpui 0.3.0`, `gpui_platform 0.3.0`, `global-hotkey 0.11`, `windows 0.62` → unify on workspace `windows` pin) | - `WindowKind::PopUp` + `WindowBackgroundAppearance::Transparent` + `inactive_frame_interval: None` setup<br>- `src/win32_overlay.rs`: `HasWindowHandle` → `HWND`, `SetWindowLongPtrW` preserving `WS_EX_NOREDIRECTIONBITMAP \| WS_EX_LAYERED` while toggling `WS_EX_TRANSPARENT \| WS_EX_NOACTIVATE` (never calling `UpdateLayeredWindow`), `SW_SHOWNA`/`HWND_TOPMOST`/`SWP_NOACTIVATE`, `GetClientRect`/`ClientToScreen`/`GetDpiForWindow` snap<br>- Main-thread `GlobalHotKeyManager` → `async_channel` → `cx.spawn` bridge | `crates/warmon-ui/src/platform_window/` & `crates/warmon-ui/src/hotkeys/` (**M0.1** minimal shell pin check; **M4.3** overlay driver & hotkeys) | Delete `.scratch/wfhelper-gpui-rewrite/prototypes/07-gpui-overlay` once **M4** passes live Windows overlay gate in [VERIFICATION_CHECKLIST.md](./VERIFICATION_CHECKLIST.md). |
| `prototypes/08-ocr-capture` (`ort 2.0.0-rc.15`, `ndarray 0.17`, `fast_image_resize 6.2`, `windows 0.101`, CPU ORT `v1.24.3`) | - `src/capture.rs`: `PerMonitorV2` DPI setup + RAII Win32 GDI `BitBlt`/`GetDIBits` full-window & direct sub-region capture<br>- `src/winrt_ocr.rs`: `RoInitialize(RO_INIT_MULTITHREADED)` + in-memory `DataWriter` → `SoftwareBitmap::CreateCopyWithAlphaFromBuffer` / `CreateCopyFromBuffer` → `OcrEngine::RecognizeAsync`<br>- `src/preprocess.rs` & `src/onnx_ocr.rs`: `ort::init_from()?.build()?` API-24 setup, DBNet unclip (`1.55`) + `pad_x=12px` / `pad_y=4px` + row-merge, 97-class `en_PP-OCRv4_mobile_rec` trailing-space vocab probe<br>- `fetch-assets.ps1`: pinned model/ORT URLs → translate into SHA-256-verified Rust `xtask fetch-ocr-assets` (Windows + Linux)<br>- Sanitized MIT Relic Reward & Riven ROI PNGs → seed `tests/fixtures/ocr/` | `xtask` (**M0.2**), `crates/warmon-ocr` & `crates/warmon-platform` (**M4.1** / **M4.2**), `tests/fixtures/ocr/` (**M4.1**) | Delete `.scratch/wfhelper-gpui-rewrite/prototypes/08-ocr-capture` once **M4** passes CI `ocr-golden` on Windows + Linux and live Windows capture gate; delete entire `.scratch/` archive at **M6** closeout. |

---

## 5. Explicit Out-of-Scope Boundaries

The following capabilities are deliberately excluded from this specification and will not be implemented under **M0–M6**:
- Hosted caching backend / Cloudflare Worker.
- Drop-in compatibility with WFHelper's on-disk JSON config/storage format (standard external imports `inventory.json`, AlecaFrame `lastData.dat`, GDPR/AlecaFrame exports, and `EE.log` are supported).
- macOS support.
- SteamOS Game Mode (`gamescope` single-window compositor).
- Auto-updater, code-signed installers, packaging distribution (MSI/AppImage/Flatpak), and analytics/telemetry reporting.
- Patreon supporter perks and remote feedback submission.
- Pixel-for-pixel Electron CSS cloning, legacy CSS theme packs, and non-English UI translation bundles upfront (the Fluent i18n layer and 14-locale `GameDataLocale` are built in from day one).
