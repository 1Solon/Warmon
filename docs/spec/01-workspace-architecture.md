# Workspace Architecture, Crate Seams & Headless Guarantee

Architectural rationale is permanently recorded in [ADR-0001: 7-Crate Workspace DAG and Headless Tokio-to-GPUI Seam](../adr/0001-workspace-crate-architecture-and-headless-seam.md).

## 1. Workspace Crate Topology & Dependency DAG

Seven deep-module crates under `crates/` in a strict unidirectional DAG, plus an `xtask` automation crate excluded from workspace `default-members`:

```text
warmon-domain (zero IO, zero async, zero OS, zero GPU)
  ▲         ▲          ▲           ▲
  │         │          │           │
storage   network     ocr       platform (background OS adapters + test-support fakes)
  ▲         ▲          ▲           ▲
  └─────────┴──────────┴───────────┘
                       │
                  warmon-app (Tokio runtime, orchestrator, state snapshots, event bus)
                       ▲
                       │
                  warmon-ui (+ warmon bin: GPUI 0.3.0, gpui-kit, UI-thread tray/hotkeys & overlay hooks)
```

- **`crates/warmon-domain`**: Pure, zero-IO domain types, value objects, invariants, algorithms (Riven 30-bit fingerprinting/grading/similarity, squad Relic EV, depth-4 Foundry Chain buildability, DP Mastery relic completion probability, 3-stage Trade→WFM matcher, 8-rule Safe-to-Sell engine, Relic Planner ranking, FIFO Cost Lots, KIM dialogue solver), pure state reducers (`TelemetryReducer`, `OverlayOrchestrator`, `NotificationRouter`), and pure parsers (`EE.log`/DBWIN line parser, `inventory.json` & AES-128-CBC AlecaFrame `lastData.dat` decryptor, GDPR CSV/JSON importer, Riven log state machine). *(Historical note: Arbitration/Profit-Taker run parsers were retired alongside Run Analysis.)*
- **`crates/warmon-storage`**: Depends only on `warmon-domain`. Concrete deep repository modules over `rusqlite` (embedded SQLite + versioned migrations) and atomic config/icon-cache file helpers. No hypothetical `Repository` trait layer — headless tests run against real `SQLite :memory:` with production migrations.
- **`crates/warmon-network`**: Depends only on `warmon-domain`. Concrete deep clients (`WfmClient` v2/v1 + `WfmSocket` with global `2.5 req/s` scheduler, `CatalogSyncClient` with DE Public Export LZMA header patch + control-char scrubber, `WarframeApiClient`, `WorldStateClient`, `WebhookClient`) with injectable base URLs and a shared `Clock` seam for deterministic local mock-server tests.
- **`crates/warmon-ocr`**: Depends only on `warmon-domain`. Frame preprocessing, 3-tier layout detection, ONNX Runtime (`ort` `load-dynamic`) inference behind a default-on `onnx` feature, and catalog fuzzy matching. Operates solely on raw `ImageFrame` buffers and defines two real trait seams: `ModelInference` (`ort` vs. test fake) and `PlatformOcr` (WinRT vs. Linux no-op vs. test fake).
- **`crates/warmon-platform`**: Single crate depending only on `warmon-domain`, containing narrow traits, `#[cfg(windows)]` / `#[cfg(target_os = "linux")]` adapters, and `test-support` feature-gated in-memory fakes for **background** OS capabilities (`ScreenCapturer`, `GameWindowTracker`, `GameProcessTracker`, `DebugStreamSource`, `LogFileWatcher`, `GameMemoryReader`, `SecretStore`, `SystemOcr`, `Notifier`, `AudioPlayer`).
- **`crates/warmon-app`**: Depends on all five headless crates above. Owns the dedicated multi-thread **Tokio** runtime, background sync/polling schedulers, unified game-event pipeline, overlay trigger state machines, notification router, and crash-safe Bulk Sell journal executor. Accepts injected adapters so full end-to-end integration tests boot `warmon-app` headlessly with `SQLite :memory:`, local mock HTTP/WS, and `test-support` fakes.
- **`crates/warmon-ui`** (hosting the single `warmon` binary entrypoint): Depends on `warmon-app`, `warmon-domain`, `gpui = "0.3.0"`, `gpui_platform = "0.3.0"`, and `gpui-kit`. Owns all 16 views (14 sidebar views + embedded Resources + Setup), 6 overlay window roles, theming, Fluent i18n, popouts, AND OS hooks tied to GPUI's main GUI thread (`tray-icon`, `global-hotkey`, Win32 `HWND` `SetWindowLongPtrW` click-through, Wayland `WindowKind::LayerShell` + `set_input_region`, X11 `XcbWindowHandle` XShape).
- **`xtask`** (excluded from workspace `default-members`): Developer/CI automation (`check`, `check-deps`, `fetch-ocr-assets`, `build-seed`, `stage-assets`, `test-ocr`, `check-upstream-schemas`).

## 2. Async Runtime & `warmon-app` ↔ `warmon-ui` Interface (`AppHandle`)

- Headless crates standardize on **Tokio** (native `#[tokio::test]`, zero GPUI coupling).
- `warmon-ui` bridges Tokio ↔ GPUI's foreground (`smol`) executor via a narrow 3-primitive `AppHandle`:
  1. `dispatch(AppCommand)` — typed UI intents (with optional oneshot reply for mutations/exports).
  2. Per-slice immutable snapshots (`Arc<InventoryState>`, `Arc<MarketState>`, `Arc<OverlayState>`, `Arc<WorldState>`, etc.) published via `tokio::sync::watch` so views clone cheap `Arc`s with automatic coalescing and never block rendering on SQLite/HTTP.
  3. Bounded `AppEvent` stream (`async-channel`) for discrete events (overlay show/hide/update, trade whispers, toasts, sync errors) drained by one GPUI `cx.spawn` bridge task.

## 3. Single Binary & Pre-GPUI CLI Dispatch

- Single `warmon` executable dispatches lightweight CLI subcommands **before** initializing GPUI:
  - `warmon trigger <action>` (Linux Sway/wlroots Unix-socket & Windows named-pipe hotkey trigger),
  - `warmon replay <path>` (headless `TelemetryReducer` diagnostic replay of `.log`, `.log.gz`, or Scenario Fixtures),
  - `--data-dir <path>` (profile isolation for alt accounts & IPC scoping),
  - `--safe-mode` (non-destructive fallback to default theme and layout).

## 4. Headless Compilation & Test Guarantees

- `.cargo/config.toml` alias `cargo test-headless` (`cargo test --workspace --exclude warmon-ui`) builds and executes all domain, storage, network, OCR-logic, platform-fake, and `warmon-app` tests with zero GPU, display server, Windows SDK `fxc.exe`, Linux PipeWire headers, or ORT dylib.
- Linux PipeWire portal capture is gated behind a `linux-pipewire` feature (enabled by default in `warmon-ui` on Linux; optional in headless Linux test environments without `libpipewire-0.3-dev`/`libclang-dev`).
- Real ONNX Runtime golden OCR tests run via `cargo xtask test-ocr` when `.cache/ocr-assets/` or `ORT_DYLIB_PATH` is present so default `cargo test-headless` passes out of the box.
- Automated `cargo metadata` dependency-tree guard (`cargo xtask check-deps`) fails if `gpui`, `gpui_platform`, or `gpui-kit` ever appear in any crate other than `warmon-ui`, or if `unsafe` appears outside audited FFI submodules.
- Shared deterministic fixtures live under workspace `tests/fixtures/` (scenarios, sanitized OCR ROIs, golden PNG cards, frozen SQLite DBs, synthetic test seed); fakes live behind `test-support` features on `warmon-platform` and `warmon-ocr`.

## 5. Workspace Conventions, Style Guide & Renovate Spec (Scaffolded in M0)

- **Manifest & pins**: `[workspace.package]` uses `edition = "2024"`, `rust-version = "1.100"`; all external versions centralized in `[workspace.dependencies]`. Pin `gpui = "0.3.0"`, `gpui_platform = "0.3.0"`, and `longbridge/gpui-kit` at a locked git rev `>= 8ee238fc` (migrating to crates.io `0.14.0` once released so `gpui-pre` never enters `Cargo.lock`).
- **`rustfmt.toml` (stable-only keys)**: `edition = "2024"`, `max_width = 100`, `use_field_init_shorthand = true`, `use_try_shorthand = true`.
- **`[workspace.lints]`**:
  - `rust.unsafe_code = "deny"` workspace-wide, with explicit crate-level opt-in restricted to audited FFI submodules of `warmon-platform`, `warmon-ocr`, and `warmon-ui::platform_window`.
  - `clippy.all = "warn"`, `clippy.pedantic = "warn"` (selectively allowing noisy pedantic lints such as `module_name_repetitions` / `missing_errors_doc` where appropriate), `clippy.unwrap_used = "deny"` and `clippy.dbg_macro = "deny"` in non-test code (tests may allow `unwrap_used`).
- **Errors & observability**: `thiserror` typed errors in all library crates; `anyhow` restricted to the `warmon` binary and `xtask`; `tracing` structured diagnostics with an always-on secret-redacting formatter (redacting `?accountId=&nonce=`, WFM JWTs, webhook URLs, and OS user paths).
- **`docs/STYLE_GUIDE.md`** *(authored in M0)*: Documents crate/module layout, deep-module seam rules, mandatory `// SAFETY:` invariants on every `unsafe` block, error/tracing & secret-redaction rules, GPUI view/entity conventions, and headless test expectations.
- **`renovate.json`** *(scaffolded in M0, PR-based updates)*:
  - `extends: ["config:recommended", ":semanticCommits"]`, `automerge: false`, `prConcurrentLimit: 5`, weekly schedule, `lockFileMaintenance: { enabled: true }`.
  - Coupled package groups:
    1. `gpui`, `gpui_platform`, `gpui-kit` (including git-ref tracking while pinned prior to `0.14.0`),
    2. `windows` and `windows-*`,
    3. `ort` and `ort-*`,
    4. All other Rust `minor`/`patch` updates grouped together (major updates open individual PRs),
    5. `github-actions` grouped separately.
