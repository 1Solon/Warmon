# WarMon Agent Map

Use these pointers instead of guessing paths, schemas, or endpoints:

- **Verification gate**: Run `cargo xtask check-all` before finishing (matches `.github/workflows/ci.yml`; DAG, `unsafe`, and SVG guards live in `xtask/src/check.rs`). Uses isolated `target/xtask` so it works while `cargo dev` runs; set `CARGO_TARGET_DIR=target/xtask` for ad-hoc `cargo` commands too.
- **Visual verification**: Run `cargo xtask screenshot` to capture the live WarMon window to `.cache/screenshots/warmon.png` (or `--launch --route <route>`).
- **GPUI 0.3 / `gpui-kit` patterns**: Read `docs/GPUI_PATTERNS.md` before adding virtualized lists, scrollbars, popovers/modals, custom window chrome, or SVGs.
- **Architecture & upstream endpoints**: Read `docs/SPEC.md` and `docs/spec/` when changing sync, world state, inventory, telemetry, or overlays.
- **SQLite schemas**: Read `crates/warmon-storage/schema/user.sql` and `crates/warmon-storage/schema/cache.sql` before writing queries or inspecting `%LOCALAPPDATA%\WarMon\{user,cache}.db`.
- **Runtime diagnostics**: Check `%LOCALAPPDATA%\WarMon\logs\app\warmon.log` (configured in `crates/warmon-ui/src/logging.rs`) when debugging live behavior.
- **Domain types**: Check `crates/warmon-domain/src/` (`catalog.rs`, `identifiers.rs`, `dailies.rs`, `inventory.rs`) before constructing fixtures or models.
- **UI & iconography**: Follow `.agents/rules/official-warframe-icons.md`, `docs/STYLE_GUIDE.md`, and `docs/adr/0007-bundled-wfhelper-sidebar-nav-icons.md` when editing `warmon-ui` views, badges, or icons.
- **Code review**: Apply `CODING_STANDARDS.md` during reviews.
