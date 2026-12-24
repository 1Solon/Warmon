# WarMon Agent Map

Use these workspace pointers instead of guessing paths, schemas, or endpoints:

- **Verification gate**: Run `cargo xtask check-all` before finishing (matches `.github/workflows/ci.yml`; all mechanical DAG/UI/app/network guards live in `xtask/src/check.rs`). Locally shares isolated `target/xtask` with `CARGO_TARGET_DIR=target/xtask` ad-hoc `cargo` commands so it works while `cargo dev` runs. Enable tracked git hooks via `git config core.hooksPath .githooks`.
- **Visual verification (Windows)**: Run `cargo xtask screenshot` to capture the live WarMon window to `.cache/screenshots/warmon.png` (or `--launch --route <route>`).
- **UI primitives, theme & GPUI patterns (`warmon-ui`)**: Compose views and overlays from `crates/warmon-ui/src/primitives.rs`, `components.rs`, and `WarMonTheme` tokens (`theme.rs`). Read `docs/GPUI_PATTERNS.md`, `docs/STYLE_GUIDE.md`, `.agents/rules/official-warframe-icons.md`, and `docs/adr/0007-bundled-wfhelper-sidebar-nav-icons.md` before adding or editing views, icons, popovers, scrollbars, or window chrome.
- **App runtime, workers & state (`warmon-app`)**: Check `crates/warmon-app/src/lib.rs` (orchestrator/commands), `state.rs` (8 slice snapshots), `config_worker.rs` (ordered TOML writes), `inventory_sync.rs` (acquisition/freshness/EoM diffs), `icon_worker.rs` (hydration & revision-gated publication), `telemetry_loop.rs` (`EE.log` + real-time debug stream), `kim_worker.rs`, and `diagnostics.rs`.
- **Architecture & upstream endpoints**: Read `docs/SPEC.md` and `docs/spec/` when changing sync, world state, inventory, telemetry, or overlays.
- **SQLite schemas & backup restore**: Read `crates/warmon-storage/migrations/user/`, `crates/warmon-storage/schema/cache.sql`, and `crates/warmon-storage/src/backup.rs` before writing queries, changing backup/restore locking, or inspecting `%LOCALAPPDATA%\WarMon\{user,cache}.db` (Linux: `~/.local/share/WarMon/`). `user.db` migrations are forward-only: add `000N_*.sql` and bump `CURRENT_USER_SCHEMA_VERSION` in `crates/warmon-storage/src/user_db.rs`; never edit `crates/warmon-storage/migrations/user/0001_init.sql` (tested against `tests/fixtures/db/user_v1_frozen.db`).
- **Runtime diagnostics**: Check `%LOCALAPPDATA%\WarMon\logs\app\warmon.log` (Linux: `~/.local/share/WarMon/logs/app/warmon.log`, configured in `crates/warmon-ui/src/logging.rs`) when debugging live behavior.
- **Domain types**: Check `crates/warmon-domain/src/lib.rs` for all exported models and modules before constructing fixtures or types.
- **Code review**: Apply `CODING_STANDARDS.md` during reviews.
