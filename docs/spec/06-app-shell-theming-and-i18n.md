# GPUI Main App Shell, 17-View Navigation, Theming & Fluent i18n

Architectural rationale is permanently recorded in [ADR-0006: GPUI Reactive App Shell, Native Two-Layer TOML Theming, and Compile-Time Fluent i18n](../adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md).

## 1. Main Window Chrome, 17-View Navigation & Workspace Layouts

- **Custom GPUI Titlebar:** Frameless window controls paired with a compact status strip surfacing:
  1. `warframe.market` presence selector pill (`Ingame` / `Online` / `Invisible` + hold timer),
  2. Live Inventory / `TelemetryHealth` / `NetworkHealth` / `Overlay Health` status indicator pill (opening `Settings → About` System Health on click),
  3. Global quick-search / Command Palette trigger (`Ctrl+K`),
  4. In-app **Notification History** bell (backed by `user.db::notification_log`).
- **17-View Topology (15 Sidebar Views + 1 Embedded + 1 First-Run Wizard):**
  - Collapsible (icon-only **Rail**), drag-resizable, user-reorderable/hideable/renameable left **Sidebar**: one flat list of **Nav Entries** (no group headings), by default in the order `Dashboard`, `Inventory` (embedding `Resources` as a sub-tab and `Everything` chip), `Foundry`, `Mastery`, `Stats`, `World`, `Syndicates`, `Market`, `Market Analysis`, `Relics`, `Wiki`, `Rivens`, `Run Analysis` (Arbitrations + Profit-Taker), `Missions`.
    - *Footer-pinned:* `Settings` and the collapse control.
  - `Setup` runs as a full-window first-run onboarding wizard (not a sidebar item; re-launchable non-destructively from Settings).
- **Smart Landing Route & Navigation History:**
  - First launch opens `Setup`; subsequent launches open `Inventory` when an `InventorySource` is configured, or `World` when `InventorySource::None` (overrideable in Settings to `Dashboard` or *Last Active View*).
  - Typed `Route` enum supports deep-link payloads (e.g., `Route::RunAnalysis { tab, run_id, node_filter }`, or cross-view jumps from detail Sheets to `Foundry` / `Relics` / `Market Browse`) with browser-style `Alt+Left` / `Alt+Right` (and mouse back/forward) route history.
- **Structured Layouts & Workspaces (`workspaces.toml`):**
  - Multi-section views (`Dashboard`, `World`, `Market Analysis`) expose user-toggleable/reorderable sections and views with side panels (`Inventory` + `OrderBookPanel`, `Market` + `OrderBookPanel`) expose resizable splitters (no free-form 2D pixel grid).
  - Ships an implicit `Default` **Workspace** plus up to 20 named user **Workspaces** in `workspaces.toml` capturing sidebar order/visibility/collapse, section order/visibility, active filter presets, and open popouts (with a `restore_popouts_on_switch` toggle, default `true`).

## 2. View Mounting Lifecycle & Unified Inspector Host

- **Lazy Mount & Retain:** Each of the 15 main views is lazily constructed on first visit and retained as a GPUI `Entity` across route switches — preserving scroll positions, search text, active sub-tabs, and multi-selection state — while releasing heavy transient payloads (modal crafting trees, Wiki `FTS5` query batches) when closed.
- **Unified Root-Level `Sheet` / `Dialog` Host (`gpui-kit::component::Root`):**
  - Right-hand slide-over **`Sheet`** for cross-view read/inspect workflows (`ItemDetail`, `RelicDetail`, `EnemyDetail`, `RivenDetail`) callable identically from any view or popout.
  - Centered **`Dialog`** for transactional/multi-step workflows (`OrderEditor`, `BulkSellWorkbench`, `RepriceOrders`, `OverlayPlacement`).

## 3. Reactive `UiStore`, Isolated `ClockSlice` & Off-Thread Projections

- **`UiStore` GPUI `Global`:** Owns **8 independent domain slice `Entity` stores** (`InventorySlice`, `MarketSlice`, `WorldSlice`, `TelemetrySlice`, `RunsSlice`, `CatalogSlice`, `AlertsSlice`, `ConfigSlice`).
  - Driven by **one** foreground `cx.spawn` bridge task over `warmon-app`'s `AppHandle` (`tokio::sync::watch` snapshots + bounded `AppEvent` channel), calling `cx.notify()` strictly on the specific slice entity whose snapshot changed.
- **Isolated Demand-Driven `ClockSlice`:** Separate `Entity<ClockSlice>` (`now_epoch_sec`) ticked at 1 s *only* while at least one visible view or popout observes it, subscribed to solely by tiny countdown leaf views (Planet Cycles, Void Fissures, Foundry build timers, Baro departure, WFM hold timers) so dense tables never re-render every second.
- **Stale-While-Revalidate Off-Thread Projections:** Heavy view derivations (5,000+ holding sort/filter + **Safe-to-Sell** floors, squad Relic EV ranking, Mastery Roadmap DP, Foundry depth-4 chains, Wiki `FTS5` search, Trade Ledger FIFO P&L) execute asynchronously off the GPUI render thread (`120 ms` debounce for text queries, immediate for filter/sort clicks) and publish immutable `Arc<Projection>` snapshots into the view entity, keeping prior rows painted with a subtle loading indicator to eliminate flicker.

## 4. Popout Windows, System Tray, Single-Instance IPC & Safe Mode

- **Whole-View & Curated Section Popouts:** First-class `gpui_kit::open_window` windows (wrapped in `Root`, observing the exact same `UiStore` entities) supporting:
  - *Whole views* (`720×520` min): `World`, `Run Analysis`, `Market Alerts`.
  - *Curated sections* (`360×280` min): Cycles, Fissures, Fissure Alerts, Invasions, Baro, Arbi Schedule, Dailies, Market Pulse / Analytics Charts, Stats Charts, Dashboard popoutable widgets.
- **Minimal Popout Chrome & Platform-Honest Bounds:** Compact custom titlebar (target title, always-on-top pin toggle, "Jump to Main Window", close) with no sidebar/status bar. Restored main-window and popout bounds are clamped against currently connected monitors. Always-on-top pinning uses native `HWND_TOPMOST` (Windows) and `_NET_WM_STATE_ABOVE` (X11); on standard Wayland `xdg_toplevel` popouts, the pin toggle is disabled with an explanatory tooltip rather than silently faked.
- **System Tray & `QuitMode::Explicit`:** Construct `tray-icon 0.28` (`ksni` backend on Linux, Win32 main-thread loop on Windows) at startup when supported (graceful no-op if a Linux DE lacks `StatusNotifierWatcher`). Default `close_to_tray = false`; when enabled, closing the main window hides/closes it while keeping overlays, telemetry, and WFM presence alive. Tray menu: *Show WarMon*, *WFM Presence* submenu, *Pause/Resume Overlays*, *Snooze Alerts*, *Quit* (`cx.quit()`).
- **Profile-Scoped Single-Instance IPC:** Key the single-instance lock and local IPC endpoint (Windows named pipe `\\.\pipe\warmon-<data-dir-hash>`, Linux Unix socket `$XDG_RUNTIME_DIR/warmon-<data-dir-hash>.sock`) by the canonicalized `--data-dir` hash. Re-launching `warmon` focuses/restores the running main window, pre-GPUI CLI commands (`warmon trigger <action>`) route over the same socket, and alt accounts via `warmon --data-dir <alt>` run concurrently without collision.
- **Non-Destructive `--safe-mode`:** Launches using the built-in default theme and clean default window/workspace layout without overwriting user `config.toml`, `workspaces.toml`, or `themes/*.toml`.

## 5. Two-Layer Native GPUI Theme Architecture (`themes/*.toml`)

- **No Raw Custom CSS:** Native GPUI `Hsla` token system with two layers derived together on theme change:
  1. **Base UI palette** (`[palette]` + `[surface]`): Maps directly into `gpui-kit::ThemeColor` (`background`, `surface`, `foreground`, `muted`, `border`, `primary`, `accent`, `success`, `warning`, `danger`, `chart_1..5`, `table_*`, corner radius scale).
  2. **WarMon domain semantic tokens** (`[semantic]` → `WarMonTheme` `Global`): Warframe rarity colors (`common`/`uncommon`/`rare`/`legendary`), Riven grades (`S..F`) & Roll Tiers (`Great`/`Good`/`OK`/`Bad`), currency accents (`platinum`/`ducats`/`credits`/`endo`/`aya`/`vitus`), WFM presence states, Safe-to-Sell / Vaulted / Mastered badge semantics, and overlay translucency defaults.
- **4 Curated Built-In Presets:** **Orokin Dark** *(default)*, **Void Black**, **Orokin Light**, and **High Contrast Dark**, paired with WCAG AA contrast warnings in Settings.
- **Sparse User Overrides & Hot-Reload:** `themes/*.toml` files specify `[meta]` (`name`, `extends = "<preset>"`) and override only chosen keys, watched via `notify` for live reload. Syntax/validation errors fall back cleanly to the `extends` preset with a dismissible toast showing file and line details.
- **Overlay Theme Coupling:** All 6 **Overlays** inherit the active **WarMon** theme with per-overlay backdrop opacity (`0.20..=1.00`) and scale (`0.75..=1.50`), plus an optional `overlay_theme_override`.
- **Crisp Scaling & Density:** Separate global **UI Scale** (`85%`–`150%`, driven via GPUI `rem_size`) from **Content Density** (`Compact` / `Comfortable` row heights and card padding).

## 6. English-First Fluent i18n Layer & Independent `GameDataLocale`

- **Strict Locale Separation:** **`UiLocale`** (chrome, headings, tooltips, pluralized copy, number/date formatting) is strictly independent of **`GameDataLocale`** (`Auto` from `EE.cfg` or any of the 14 DE Public Export locales).
- **Domain-Split Fluent Bundles + Compile-Time Checking:** Canonical English messages live in `crates/warmon-ui/locales/en-US/{common,nav,inventory,market,relics,rivens,foundry,mastery,world,runs,settings,overlays}.ftl` embedded in the binary. `warmon-ui/build.rs` parses `en-US/*.ftl` at compile time and generates typed Rust message keys and parameter structs so missing keys or mismatched placeholders fail `cargo check`. Runtime `I18n` supports instant locale switching without restart and per-key fallback to `en-US`. Zero raw user-facing string literals in views.
- **Dual-Locale Item Resolution & Search:** **Catalog Item** names resolve `localized_names[game_data_locale]` → fallback `name_en`, while `cache.db`'s `FTS5` indexes both English and localized names so search works seamlessly in either language.

## 7. Shared High-Density Components & Keyboard Ergonomics (`warmon-ui::components`)

- **Bounded LRU `WarMonImageCache`:** Custom `impl gpui::ImageCache` capped at **512 decoded textures / 128 MiB** LRU, loading exclusively from local disk (`cache/icons/<sha256>.<ext>` via `Resource::Path`, zero direct GPUI HTTP). Missing icons display crisp category-typed SVG fallback glyphs (Warframe / Weapon / Mod / Relic / Arcane / Resource) while `warmon-app` hydrates them asynchronously and notifies only the cache entity.
- **Virtualized `DataTable` & `CardGrid`:** Standardized wrappers over `gpui-kit::Table` (multi-sort, resizable/movable columns, sticky headers) and a responsive row-chunked `uniform_list` `CardGrid` so Inventory, Mastery, Relics, Rivens, and Wiki stay 60+ fps without manual pagination.
- **Shared `OrderBookPanel`:** Collapsible right-hand pane reused identically across `Inventory`, `Market`, and `ItemDetail` Sheet — variant selector (Rank / Subtype), live Top 5 in-game Sell & Top 5 Buy **Market Orders**, `Statistics` tab (48h / 90d / All-Local charts), one-click `/w <user> ...` clipboard copy with toast confirmation, and quick "Create / Edit My Order" action.
- **Chart & Sparkline Wrappers:** Typed wrappers over `gpui-kit`'s `LineChart` / `AreaChart` / `BarChart` enforcing unique keyed `.id(...)`s (avoiding hover/path-cache collisions), compact sparkline presets (axes/grid/appear off), and dual-series absolute + delta charts with interactive crosshairs.
- **Global Command Palette & Shortcuts:** `Ctrl+K` `FTS5`-backed Command Palette (jump to view, search items/relics/drops, run quick actions); `/` or `Ctrl+F` focuses active view search; `Alt+Left`/`Alt+Right` navigates route history; `Ctrl+,` opens Settings; `Esc` dismisses the top Sheet/Dialog/Palette.
