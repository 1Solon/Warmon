# WarMon Agent Map

## Top-Level UI Directive

- **Regularised UI via reusable primitives**: Every view and shell overlay in `warmon-ui` MUST maintain one consistent sharp Orokin design language by composing from shared primitives in `crates/warmon-ui/src/primitives.rs` and `crates/warmon-ui/src/components.rs` (`view_header`, `header_stat`, `toolbar_row`, `ghost_tab`, `toolbar_button`, `filter_chip`, `action_button`, `compact_action_button`, `icon_button`, `anchored_popover`, `popover_header`, `popover_check_row`, `popover_option_row`, `dismiss_backdrop`, `subtle_tag`, `artwork_bay`, `currency_readout`, `toggle_row`, `empty_state_panel`, `empty_state_with_icon`, `section_panel`, `section_panel_with_icon`, `kpi_card`, `kpi_card_with_icon`, `responsive_grid_columns`) and `WarMonTheme` tokens. Do not hand-roll duplicate headers, tab bars, buttons, popovers, search boxes, badges, or hardcoded colors; extend `primitives.rs` / `components.rs` when a new reusable pattern is needed.

## Workspace Pointers

Use these pointers instead of guessing paths, schemas, or endpoints:

- **Verification gate**: Run `cargo xtask check-all` before finishing (matches `.github/workflows/ci.yml`; DAG, `unsafe`, SVG, theme-token, and `game_icon`-key guards live in `xtask/src/check.rs`). Uses isolated `target/xtask` so it works while `cargo dev` runs; set `CARGO_TARGET_DIR=target/xtask` for ad-hoc `cargo` commands too.
- **Visual verification**: Run `cargo xtask screenshot` to capture the live WarMon window to `.cache/screenshots/warmon.png` (or `--launch --route <route>`).
- **GPUI 0.3 / `gpui-kit` patterns**: Read `docs/GPUI_PATTERNS.md` before adding virtualized lists, scrollbars, popovers/modals, custom window chrome, or SVGs.
- **Architecture & upstream endpoints**: Read `docs/SPEC.md` and `docs/spec/` when changing sync, world state, inventory, telemetry, or overlays.
- **SQLite schemas**: Read `crates/warmon-storage/schema/user.sql` and `crates/warmon-storage/schema/cache.sql` before writing queries or inspecting `%LOCALAPPDATA%\WarMon\{user,cache}.db`.
- **Runtime diagnostics**: Check `%LOCALAPPDATA%\WarMon\logs\app\warmon.log` (configured in `crates/warmon-ui/src/logging.rs`) when debugging live behavior.
- **Domain types**: Check `crates/warmon-domain/src/` (`catalog.rs`, `identifiers.rs`, `dailies.rs`, `inventory.rs`) before constructing fixtures or models.
- **UI & iconography**: Follow `.agents/rules/official-warframe-icons.md`, `docs/STYLE_GUIDE.md`, and `docs/adr/0007-bundled-wfhelper-sidebar-nav-icons.md` when editing `warmon-ui` views, badges, or icons.
- **Code review**: Apply `CODING_STANDARDS.md` during reviews.
