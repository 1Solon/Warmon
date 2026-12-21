# WarMon — Rust Workspace Style Guide

This guide defines the coding, architecture, UI design language, safety, error-handling, privacy, and testing standards for the WarMon workspace. All mechanical rules are enforced continuously by `cargo xtask check-all`.

## Top-Level Directive: UI Consistency & Reusable Primitives

Every view, panel, toolbar, modal, drawer, and overlay in `warmon-ui` MUST speak **one consistent design language** (WarMon's sharp Orokin visual grammar) by composing from the shared primitive library in `crates/warmon-ui/src/primitives.rs` and `crates/warmon-ui/src/components.rs`:

- **Reuse before hand-rolling**: Always build page headers (`view_header`, `header_stat`), primary `36px` toolbars (`toolbar_row`, `ghost_tab`, `toolbar_button`), inline filters (`filter_chip`), buttons (`action_button`, `compact_action_button`, `icon_button`), popovers (`anchored_popover`, `popover_header`, `popover_check_row`, `popover_option_row`, `dismiss_backdrop`), data surfaces (`section_panel`, `section_panel_with_icon`, `kpi_card`, `kpi_card_with_icon`, `artwork_bay`, `subtle_tag`, `currency_readout`, `toggle_row`, `empty_state_panel`, `empty_state_with_icon`, `table_row_shell`), and responsive grids (`responsive_grid_columns` with `grid_cols(slice.len() as u16)`) from shared primitives rather than bespoke inline `div()` chains.
- **Promote repeated patterns**: If a UI pattern appears in two or more views, extract it into `primitives.rs` (re-exported via `components.rs`) and document it in `docs/GPUI_PATTERNS.md`.
- **Theme tokens only**: Never hardcode `HexColor(0x...)` or `rgb(0x...)` color literals outside `crates/warmon-ui/src/theme.rs` (enforced by `cargo xtask check-deps`). Every control must derive surfaces, borders, text, and hover states from `WarMonTheme` so all 4 presets (`Orokin Dark`, `Void Black`, `Orokin Light`, `High Contrast Dark`) stay cohesive.
- **Icons, not Unicode hacks**: Use `ui_icon`, `tinted_svg`/`tinted_svg_sized`, `nav_icon`, or `game_icon` — never raw Unicode arrows/stars/triangles (`→`, `★`, `▾`, `⚠`) or raw `gpui::svg()` calls outside `components.rs`. Every literal `game_icon`/`currency_readout`/`ui_icon_for` key is mechanically verified against `OFFICIAL_WARFRAME_UI_ICONS` by `cargo xtask check-deps`.

## 1. Crate Topology & Deep-Module Seams

WarMon follows a strict 7-crate unidirectional DAG ([ADR-0001](./adr/0001-workspace-crate-architecture-and-headless-seam.md)):

```text
warmon-domain (pure, zero IO, zero async, zero OS, zero GPU)
  ├── warmon-storage  (SQLite WAL, migrations, atomic TOML, icon LRU)
  ├── warmon-network  (WFM v2/v1 + WS, DE/WFCD/Wiki sync, WorldState, Webhooks)
  ├── warmon-ocr      (preprocessing, DBNet + CTC ONNX inference, fuzzy resolver)
  └── warmon-platform (Windows/Linux background OS adapters + test-support fakes)
        └── warmon-app (Tokio runtime, orchestrator, watch snapshots, AppHandle)
              └── warmon-ui (+ warmon bin: GPUI 0.3.0, gpui-kit, UI-thread OS hooks)
```

- **Zero GPUI leakage:** `gpui`, `gpui_platform`, and `gpui-kit` may appear **only** in `warmon-ui` (`cargo xtask check-deps` fails otherwise).
- **Prefer deep modules over shallow pass-through wrappers:** Each module should own a coherent responsibility behind a small, high-level API rather than exposing dozens of thin forwarding methods.
- **No hypothetical traits:** Introduce trait seams only where multiple real implementations exist (e.g., `Clock`, `ModelInference`, `PlatformOcr`, `warmon-platform` OS adapters + `test-support` fakes). `warmon-storage` is concrete over `rusqlite` and tested directly against `SQLite :memory:`.
- **Canonical domain language:** Follow [GLOSSARY.md](../GLOSSARY.md) strictly (`Internal Path`, `Market Slug`, `Market Variant`, `Inventory Holding`, `Overlay Role`, `Riven Contract`, etc.) and avoid banned synonyms in public APIs and UI copy.

## 2. `unsafe` Policy & Mandatory `// SAFETY:` Invariants

- `[workspace.lints.rust]` sets `unsafe_code = "deny"` globally.
- `unsafe` is permitted **only** inside explicitly audited FFI submodules of:
  - `crates/warmon-platform/src/windows/`
  - `crates/warmon-platform/src/linux/`
  - `crates/warmon-ocr/src/ffi/` (if required by ORT dynamic loading)
  - `crates/warmon-ui/src/platform_window/`
- Every `unsafe` block must be preceded by a `// SAFETY:` comment explaining:
  1. Which OS/FFI preconditions are guaranteed,
  2. Lifetime/aliasing invariants of any raw pointers or handles,
  3. How resources are deterministically released (prefer RAII drop guards).
- Never use `unsafe` in `warmon-domain`, `warmon-storage`, `warmon-network`, `warmon-app`, or GPUI view modules. `cargo xtask check-deps` audits every `allow(unsafe_code)` and `unsafe {` occurrence in the workspace.

## 3. Error Handling, Panics & Lints

- **Library crates** (`warmon-domain`, `warmon-storage`, `warmon-network`, `warmon-ocr`, `warmon-platform`, `warmon-app`): Define typed error enums with `thiserror`. Do not return `anyhow::Error` from library APIs.
- **Binaries & tooling** (`warmon` binary in `warmon-ui`, `xtask`): May use `anyhow::Result` at the entrypoint boundary.
- **No `.unwrap()` or `dbg!()` in production code:** `clippy.unwrap_used = "deny"` and `clippy.dbg_macro = "deny"` are active workspace-wide. Handle fallible paths with `?`, `.ok_or(...)`, `.unwrap_or_else(...)`, or explicit invariant checks. Test modules may use `#[allow(clippy::unwrap_used)]` or `.expect("reason")`.
- **No `todo!()` or `unimplemented!()`** in production code paths.

## 4. Tracing & Always-On Privacy Scrubbing

- Use structured `tracing` macros (`tracing::info!`, `warn!`, `error!`, `debug!`) instead of `println!`/`eprintln!` (except CLI stdout output for `warmon replay` / `xtask`).
- **Never log secrets or raw PII:** Do not log `accountId`, `nonce`, `playerId`, WFM JWTs, `Cookie`/`Authorization` headers, webhook URLs, or full OS user home paths.
- All file-bound tracing output flows through the always-on privacy scrubber before hitting disk.

## 5. Pure Clock-Parameterized State Machines & Determinism

- `TelemetryReducer`, `OverlayOrchestrator`, and `NotificationRouter` in `warmon-domain` must remain 100% pure: take explicit `now_ms: u64` timestamps and return `(effects, Option<next_deadline_ms>)`. Never call `SystemTime::now()` or `Instant::now()` inside `warmon-domain`.
- `warmon-network` and `warmon-app` inject `Arc<dyn Clock>` (`SystemClock` in production, `FakeClock` in tests).

## 6. GPUI Conventions (`warmon-ui`)

- Never block the GPUI foreground render thread on SQLite, HTTP, file decompression, or OCR. Read `Arc` snapshots from `UiStore` slices and dispatch mutations via `AppHandle::dispatch(AppCommand)`.
- Subscribe views only to the narrow `UiStore` slices they render; isolate 1-second timers into tiny leaf components subscribed to `ClockSlice`.
- All user-facing UI strings go through the compile-time verified Fluent i18n module (`crates/warmon-ui/locales/en-US/*.ftl`).
- Never use GPUI's unbounded `RetainAllImageCache` for catalog icons; use `WarMonImageCache` (`512` textures / `128 MiB` LRU) backed by local disk icons.
- **Reusable UI primitives & design language**: Follow the top-level **UI Consistency & Reusable Primitives** directive above and the primitive catalog in `docs/GPUI_PATTERNS.md`. All views use `view_header`, `toolbar_row` + `ghost_tab`, unified clearable `36px` search inputs, sharp square (`0px` radius) surfaces with `1px` `hairline_border()`, `square = true` scrollbars, and `WarMonTheme` tokens.
- **Official Warframe icons**: Follow `.agents/rules/official-warframe-icons.md` and [ADR-0007](./adr/0007-bundled-wfhelper-sidebar-nav-icons.md) for all iconography and `docs/GPUI_PATTERNS.md` for GPUI 0.3 / `gpui-kit` rendering idioms.
- **Sidebar & Titlebar**: One flat list of **Nav Entries** (`NavEntry`, ordered by the active **Workspace** via `WorkspaceLayout::nav_entries`), with Settings pinned in the sidebar footer and the Collapse toggle at the leftmost slot of the custom borderless titlebar (beside the brand wordmark and Back/Forward buttons). WFHelper sizing: 24px icons, `text_base` labels, 10px row padding. The active row gets a 15% accent fill and a 4px accent bar inset 6px top and bottom (on the **Rail** too); bundled icons are not tinted, matching WFHelper. Expanded width is 160–400px (default 300). A resize drag that ends below 120px snaps to the 64px **Rail**; the resize grip overlays the panel's right edge so it adds no width, and double-clicking it resets. `SidebarState` (collapsed + last expanded width) is owned by the shell and written whole to the active **Workspace** on every change. Bundled nav icons are pre-decoded at startup so they paint on the first frame.

## 7. Testing Expectations

- Every non-UI crate must compile and pass tests under `cargo test-headless` with zero GPU, display server, PipeWire headers, or ORT dylib.
- Add `proptest` properties for mathematical/financial invariants, `insta` snapshots for reducer/orchestrator scenario replays, and real `SQLite :memory:` tests for storage migrations and queries.
- All committed fixtures under `tests/fixtures/` must contain zero real PII (synthetic IGNs, fake 24-hex OIDs, dummy tokens).
