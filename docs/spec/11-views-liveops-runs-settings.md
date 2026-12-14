# Views Spec: Dashboard, World, Syndicates, Missions, Run Analysis, Settings & Setup

These seven live-ops, run-tracking, and configuration views build directly on [GLOSSARY.md](../../GLOSSARY.md), ADRs [0001](../adr/0001-workspace-crate-architecture-and-headless-seam.md)–[0006](../adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md), [07-import-export-and-privacy.md](./07-import-export-and-privacy.md), and [08-notifications-audio-and-webhooks.md](./08-notifications-audio-and-webhooks.md).

## 1. Dashboard (`Route::Dashboard`)

- **10 Toggleable/Reorderable Widgets (Structured Grid, Persisted per `Workspace` in `workspaces.toml`):**
  1. `Planet Cycles` *(popoutable)*
  2. `Void Fissures` *(popoutable, full-width span hint)*
  3. `Foundry Ready` *(claimable builds + nearest completion countdown)*
  4. `Market Alerts` *(recent hits, popoutable)*
  5. `Mastery Goals` *(pinned **Mastery Plan** progress)*
  6. `Baro Ki'Teer` *(live visit / arrival countdown, popoutable)*
  7. `Inventory Value` *(Prime-only vs. All-Tradables portfolio value)*
  8. `Trade Summary` *(today / 7d net Platinum & recent **Trades**)*
  9. `Last Mission` *(compact mirror of latest **Mission Run**)*
  10. `Recent Runs` *(latest **Arbitration Runs** & **Profit-Taker Runs**, popoutable, full-width span hint)*
- **Responsive Layout & Customization:** Responsive 1–3 column auto-flowing card grid (honoring full-width span hints) with an **"Edit Widgets"** drawer/popover for toggling visibility and reordering.
- **Unconfigured-Source Degradation:** When `InventorySource::None` (or mission tracking is disabled), Inventory/Mission-dependent widgets (`Foundry Ready`, `Mastery Goals`, `Inventory Value`, `Last Mission`) auto-hide by default with a concise note in the widget customizer (re-enableable manually at any time).
- **Widget-Local Settings & Popouts:** Widget-level display tweaks persist locally without mutating full-view filters. The 5 popoutable widgets open as `360×280`-minimum GPUI popout windows observing `UiStore` directly.
- **Clock & Polling Ref-Counting:** Countdown leaf components subscribe to `ClockSlice` (1 s tick only while observed), and visible `Dashboard` (or World/World-section popouts) holds an active **World State** polling ref-count (`60 s` active / `5 min` idle with Warframe closed / `0` offline).

## 2. World (`Route::World { tab }`)

Popoutable as a whole view (`720×520` min) plus curated `360×280` section popouts (`Cycles`, `Fissures`, `Fissure Alerts`, `Invasions`, `Baro`, `Arbi Schedule`, `Dailies`).

- **Sub-Tab 1 — `World` (14 Toggleable/Reorderable Sections in `workspaces.toml`):**
  1. **Week Overview:** Weekly resets, active Circuit rotation, Archon Hunt, Prime Resurgence, and Baro status.
  2. **Planet Cycles:** Earth, Cetus, Orb Vallis, Cambion Drift, and Duviri Mood with 1 s `ClockSlice` countdowns and inline per-cycle bell toggle, optional target-phase filter, and `lead_minutes` (`0..=30`, default `3`) feeding the `WorldState` **Notification Source**.
  3. **Reset Timers:** Daily (`00:00 UTC`), Sortie, Weekly (`Monday 00:00 UTC`), and Steel Path Honors timers.
  4. **Prime Resurgence (Varzia):** Active featured Primes & relics with owned/mastered/subsumed badges; clicking opens `ItemDetail` / `RelicDetail` Sheet.
  5. **The Circuit:** Current Normal & Steel Path reward tracks plus expandable multi-week full rotation schedule with Incarnon and owned/mastered badges.
  6. **Steel Path Honors:** Current + upcoming weekly rotation computed locally via pure `warmon-domain` math.
  7. **Void Fissures:** Live fissures filtered by `All` / `Normal` / `Steel Path`, tier chips (`Lith`/`Meso`/`Neo`/`Axi`/`Requiem`/`Omnia`), optional Railjack Void Storm toggle, and 1 s expiry countdowns.
  8. **Fissure Alert Rules:** Inline rule builder matching `(tier, mission_type, steel_path: Any | Normal | SteelPath, optional planet/node)` — deduped per DE fissure `id` via the `WorldState` source — paired with a **"Delivery & Sound Settings →"** deep link to `Settings → Notifications`.
  9. **Invasions:** Attacker vs. defender rewards, completion progress bar, high-value highlights (Reactor/Catalyst/Forma/Exilus), and owned/mastered badges.
  10. **Darvo's Deal:** Featured item, discount %, remaining stock, and expiry timer.
  11. **Vendor Rotations:** Coda & Tenet Ergo Glast weapon rotations (parsed from Wiki raw + local 4-day UTC boundary timer) with valence element and owned/mastered badges.
  12. **Nightwave:** Active acts and Cred Shop offerings (Wiki raw) with owned/mastered badges.
  13. **Baro Ki'Teer (Live):** Current stock with owned/mastered badges, Ducat/Credit totals calculator, and arrival/departure alert toggles (`WorldState` source); wishlist matches route solely through `MarketAlerts`.
  14. **Syndicate Bounties:** Cetus, Orb Vallis, Cambion Drift, Zariman, Entrati/Cavia, and The Hex bounty tiers (`oracle.browse.wf/bounty-cycle`) with drop tables and `ItemDetail` Sheet click-through.
- **Sub-Tab 2 — `Arbis` (1-Year Arbitration Schedule):**
  - Reads `cache.db::arbi_schedule` (`browse.wf/arbys.txt`, hourly `If-None-Match`) with lookahead range selector (`24h` / `7d` / `30d` / `1y`) and filters (mission type, faction, favorites-only, tier).
  - Rows display time/countdown, node, planet, mission type, faction, tileset, favorite star (`user_pins(kind = 'favorite_arbi_node')`), one-off occurrence reminder (`user_pins(kind = 'arbi_occurrence_alert')`, `lead_minutes` `0..=30`, default `5`), optional toggleable bundled community Arbitration tier badges (`S`/`A`/`B`/`C`/`D`), and click-through to matching past runs in `Run Analysis`.
- **Sub-Tab 3 — `Dailies` (WFHelper-Style Two-Column Checklist & Live-Ops Board):**
  - **2-Column Collapsible Card Layout (5 Sections):** Left column hosts **Daily** (Sortie, Steel Path Incursions `0/5`, Cephalon Simaris, Syndicate standing cap, Daily Focus cap), **Nightwave** (sub-grouped into `Daily Acts`, `Weekly Acts`, `Elite Weekly Acts`, with season countdown + earned standing in the header), and **Alerts**; right column hosts **Weekly** (Archon Hunt, The Circuit Normal & Steel Path, Netracells `0/5`, Deep Archimedea, Temporal Archimedea, Break Narmer (Kahl), Help Clem, Ayatan Treasure Hunt, The Descendia Normal & Steel Path, 1999 Calendar tasks, Steel Path Honors) and **Vendors** (Palladino, Acrithis, Bird 3 Archon Shard, Yonta, Tenet melee rotation, Coda weapon rotation, Baro Ki'Teer, Varzia, Darvo's Deal).
  - **High-Density Flat Rows & Inline Drawers:** Collapsible section headers with `done/total` progress bar and reset countdown; flat `1px`-divided rows with square checkboxes (accent highlight when auto-completed), muted strikethrough on completion, `- count/target +` steppers, urgency-colored countdowns (`<1h` warning, `<10m` danger), external `wiki.warframe.com` links, and **no boxed standing/level badge pills** (retaining only plain-text `current/required` partial progress on active Nightwave acts). Expandable `▶` drawers show Sortie/Archon mission lines, clickable official-art Circuit/Varzia/Darvo item strips with owned/subsumed markers, Tenet/Coda weapon strips with live Wiki element & `%` bonuses, and upcoming 1999 Calendar days (challenges, clickable reward chips, and perks).
  - **Auto-Completion & Freshness Rules:** Pure evaluator in `warmon-domain` (recomputed in `warmon-app` on **Inventory** sync and **World State** refresh) auto-completes provable activities from the raw DE **Inventory Baseline** with a read-only auto-floor (`Sortie`, `Archon Hunt`, `SP Incursions 0/5`, `Syndicate standing cap`, `Daily Focus cap`, `Netracells 0/5`, `Kahl`, `Help Clem`, `Ayatan Treasure Hunt`, and `Alerts` via `CompletedAlerts`), guards timeless daily pools (`DailyAffiliation`, `DailyFocus`, `LibraryActiveDailyTaskInfo`) with `freshness_ms >= today_utc_start`, and keeps ambiguous signals informational-only (Simaris scans, Deep/Temporal Archimedea score, Nightwave partial progress). Nightwave & 1999 Calendar text resolves from cached `browse.wf/warframe-public-export-plus/` (`ExportChallenges.json` + locale dict in `cache.db`) with `warframestat.us` fallback.
  - **Search, Customization & Persistence:** Top toolbar with status hint, Search (matching titles, subtitles, and expanded drawer contents), and Customize mode (hide/show tasks or Nightwave/Alerts sections, swap Daily↔Weekly on clock-driven tasks, add up to 30 custom tasks with `1–99` targets, Reset Defaults). Persisted in `user.db::user_pins(kind = 'dailies_state')` keyed by **Reset Window** (auto-resetting on rollover and pruning expired `nw:*`/`alert:*` rows); clock-driven tasks stay interactive offline while World-State-keyed tasks lock until a live **Reset Window** is known.
- **Sub-Tab 4 — `Baro` (Standalone Historical Visit Planner):**
  - Driven locally by `user.db::baro_visits` / `baro_visit_items` (offline baseline seed + automatic upsert on every live Baro weekend).
  - Computes per-item last-seen date, total appearances, average/median visit interval, estimated next return window, and an **`Overdue`** highlight; provides search/filters (Unowned, Overdue, Category), owned/mastered badges, and a 1-click **Wishlist Alert** pin creating/toggling a Baro **Market Alert** rule.
  - Exposes an explicit **"Sync Baro History"** action (plus automatic best-effort gap check when `> 14 d` have passed since the last recorded visit) fetching `wiki.warframe.com/w/Baro_Ki'Teer/Trades?action=raw`, falling back silently to local `user.db` data if offline or if wiki markup changes.

## 3. Syndicates (`Route::Syndicates`)

- **Three Grouped Sections:**
  1. **Normal (6 Relay Syndicates):** Steel Meridian, Arbiters of Hexis, Cephalon Suda, The Perrin Sequence, Red Veil, New Loka (with full Ally `+50%` / Opposed `-50%` / Enemy `-100%` relationship graph).
  2. **Open World:** Ostron, The Quills, Solaris United, Vox Solaris, Ventkids, Entrati, Necraloid, The Holdfasts, Cavia, The Hex.
  3. **Other:** Cephalon Simaris, Conclave, Operational Supply, Kahl's Garrison.
- **Standing & Goal Planning:**
  - Hydrates current standing, rank/title, standing-to-next-rank, and remaining daily cap from `user.db::inventory_syndicates` against bundled rank/sacrifice tables (degrades cleanly to a read-only rank & sacrifice planner when `InventorySource::None`).
  - Per-syndicate **Target Rank Goal** selector (`1..=5`, persisted in `user_pins`): computes initiation + per-step sacrifices, including **negative-to-neutral rank sacrifices (`-2 → -1 → 0`)**.
  - Persisted per-step **"Already paid"** checkbox (`user_pins`) allows excluding sacrifices Warframe will not charge twice.
  - Clicking any sacrifice item opens the shared `ItemDetail` Sheet alongside a direct Wiki link.
- **Sticky Totals Sidebar:**
  - Aggregates total Credits and missing vs. owned sacrifice items across all active goals.
  - Computes **Days to Goal** per shared daily standing cap pool (`16,000 + 500 × MR` shared across the 6 Normal Relay syndicates; separate pools per Open World hub / Simaris / Conclave). Defaults to pure daily-cap days, with an opt-in **"Include banked tokens"** toggle deducting currently owned turn-in items.
  - Surfaces **50% Ally spillover** notes and prominent **Alignment Conflict Warnings** whenever selected target goals span Opposed or Enemy Relay syndicates.

## 4. Missions (`Route::Missions`)

- **Tracking Status Strip:** Always displayed at the top of the view, reporting today's and total recorded **Mission Runs**, active mode (**`Live Post-EOM Heap Diff`**, **`Fallback: Next Sync`**, or **`Disabled`**), and a 1-click deep link to `Settings → Inventory`.
- **Capture, Fallback Attribution & Noise Hygiene:**
  - Hub visits (`is_hub = true`) never generate `Mission Run` rows.
  - When `mission_tracking_enabled` is on and post-EOM resident heap diffing is disabled or misses Warframe's transient heap window (or under `InventoryFile` / `AlecaFrame` watching), the next regular inventory sync after `>= 1` completed mission records the positive delta with an explicit **`Approximate`** badge (`is_approximate = 1`).
  - Aborted/failed missions with **zero** captured loot are hidden by default (toggleable via **"Show empty/aborted"**).
- **Controls, Valuation & History:**
  - Period tabs (`Today`, `7d`, `30d`, `All`), Mission Type / Location filters, debounced item search, and a valuation toggle (**Value at Capture** default vs. **Current Cached Prices**).
  - **`Latest Mission` Hero Card**, **`Period Totals` Card**, and **Virtualized Expandable Mission Log (`DataTable`)** with `ItemDetail` click-through and per-row/bulk delete.

## 5. Run Analysis (`Route::RunAnalysis { tab, run_id, node_filter }`)

Popoutable as a whole view (`720×520` min) with two main tabs (`Arbitrations` and `Profit-Taker`), deep-linked from the `ArbiSummary` **Overlay**, **Notification History**, and `World → Arbis`.

- **Shared Live Tracking, Import & Archive Controls:**
  - **Pinned Live Run Card:** Active host runs (`ArbiRunUpdated` / `ProfitTakerRunUpdated`) appear at the top of their tab. When `RunTelemetryUnavailable { ClientNotHost }` fires, a concise non-host banner explains why host-only telemetry is unavailable.
  - **Streaming `EE.log` / `.log.gz` Importer:** Invokes the `256 MiB` streaming `TelemetryReducer` replay and displays the full breakdown (`imported`, `duplicates_skipped`, `non_host_skipped`, `too_short_skipped`).
  - **Raw Log Archive Management:** Shows disk usage of `logs/runs/{arbi,pt}/*.log.gz`, deletes a run's `.log.gz` when that run is deleted, and offers a non-destructive **"Prune Raw Logs (> N days)"** action retaining parsed SQLite summaries, charts, tags, and notes.
  - **Pure-Rust Offscreen PNG Summary Card Export:** Deterministic pure-Rust 2D rasterizer (`tiny-skia` + bundled OFL-1.1 font + `png`, testable headlessly), alongside default-sanitized raw `.log`/`.log.gz` export and "Reveal in File Manager".
- **Tab 1 — `Arbitrations`:**
  - Filters: min Vitus, mission type, node, min rotations, min duration, source (`Live` / `Imported`), tag, and **"Hide duplicates"** (`±60 s` fingerprint match).
  - Multi-select actions: mass-tag, mass-delete, and **Side-by-Side Comparison** (up to **4 runs**: metric diff table + overlaid DPM and Saturation charts).
  - **Run Detail:** Editable **Actual Vitus Essence** (auto-populated from matching post-EOM `Mission Run` diff when available, badged `Auto-filled from mission diff`), **Tags**, **Notes**, **Vitus Luck** calculator & 7-quantile probability table (`99%`..`1%` + Abramowitz-Stegun percentile), typed GPUI charts (DPM, Drone Cadence, Enemy Saturation `>= 15`, Rotation/Wave grid, Timeline, Squad list), and **Interactive Minimap Spawn Overlay** (native GPUI `img()` over lazy-cached `arbi.guide` minimaps layered with a custom GPUI `canvas` vector overlay).
- **Tab 2 — `Profit-Taker` (`Runs` & `Analytics` sub-tabs):**
  - `Runs` filters: squad size (`Solo` / `2p` / `3p` / `4p`), status (`Complete` / `Incomplete` / `Bugged` / `Host Migration`), date range, source, tag, hide duplicates; multi-select mass-tag, mass-delete, and **4-run Comparison**.
  - **Personal Best (PB) Crown Badges:** Tracked separately per squad size, excluding `bugged` and `host_migration` runs by default.
  - **Run Detail:** Flight duration (`Flight Unreliable` badge when flagged), 4-phase split breakdown (shield vulnerability elements & switch timings, player-perspective mirrored legs `FL`/`FR`/`BL`/`BR`, body vulnerable, pylons), editable tags/notes, offscreen PNG export, and sanitized raw log export.
  - **`Analytics` Sub-Tab:** PB progression chart by squad size, per-phase average & best splits + theoretical **Sum of Best**, shield element frequency & average time, completion rate, and toggle to include/exclude bugged/host-migrated runs.

## 6. Settings (`Route::Settings { category }`)

Structured into 6 categories with a **cross-category top search bar**. All changes apply and persist immediately; settings requiring a process restart display an explicit inline **"Restart required"** pill and a 1-click **"Restart WarMon"** button.

1. **`General`:** `UiLocale`, `GameDataLocale`, smart landing route override, `autoFocusSearch`, badge defaults, `Hide Claimable`, `Hide Founder Items`, **Launch at Login** (Windows `HKCU\...\Run` / Linux XDG autostart `.desktop` — drops PowerShell Task Scheduler watcher), `close_to_tray` (`false` default), Windows-only **Block Third-Party DLL Injection** (`SetProcessMitigationPolicy`, default `true`, `Restart required`), **User Backup** `.zip` export & restore, portable customization import/export, **Clear Caches**, **Factory Reset**, and **Re-run Setup Wizard**.
2. **`Notifications`:** Inline `NotificationHealth` summary, master enable + 6-source routing matrix, `trade_desktop_notifications`, `notify_ingame_whisper_while_focused`, Windows reminder-mode opt-in, streamer privacy toggles, audio controls (Built-in / Custom `<= 5 MiB` / OS System Sound, volume, **"Test Sound"**), **Webhook Target** manager (up to 5 named targets, `SecretStore`-only URLs, circuit-breaker status, **"Send Test Webhook"**), **Quiet Hours**, `native_only_while_game_running`, `respect_os_dnd_for_audio`, **"Test Native Toast"**, and **Notification History** clear control.
3. **`Inventory`:** Mutually exclusive `InventorySource` selector (`None`, `LiveMemory`, `InventoryFile`, `AlecaFrame`) + live `TelemetryHealth`, post-EOM resident heap diffing toggle, live Arbitration/Profit-Taker tracking toggle, Windows DBWIN opt-out, custom `EE.log`/Proton log overrides, file watcher picker + auto-detect suggestions, manual **"Sync Now"**, lossless 64-bit `inventory.json` export, manual `accountId` + DE **Personal Profile** refresh, and opt-in WFM presence / trade auto-close automation toggles (`false` default).
4. **`Overlay`:** `Overlay Health` diagnostics banner, embedded native GPUI **Placement & Layout Studio** (anchor dragging, opacity, density, scale, field toggles, section order, **"Reset Defaults"**, per-role **"Test Trigger (Live on Screen)"**), hotkey recorder (6 actions + Wayland/wlroots `warmon trigger <action>` snippets), Warframe UI scale (`Auto` from `EE.cfg` vs. manual override), and **OCR Debug Captures** toggle (`false` default, ROI-only 20-capture ring buffer, warning banner, **"Purge Debug Captures"**, auto-purge on disable).
5. **`Appearance`:** 4 built-in presets (`Orokin Dark`, `Void Black`, `Orokin Light`, `High Contrast Dark`), visual color swatches/pickers with live **WCAG AA contrast badges** writing sparse `themes/<name>.toml` overrides + **"Open TOML File"**, `overlay_theme_override`, global UI Scale (`85%–150%`), Content Density, sidebar customization, **Workspace** manager (`Default` + 20 named workspaces), and `--safe-mode` recovery note.
6. **`About`:** Unified **System Health** dashboard aggregating all four live health snapshots (**`TelemetryHealth`**, **`NetworkHealth`**, **`Overlay Health`**, and **`NotificationHealth`**), **"Export Diagnostic Bundle (.zip)"**, **"Open Data Folder"**, app version/platform metadata, and open-source license attributions.

## 7. Setup (`Route::Setup`)

Full-window first-run onboarding wizard (excluded from sidebar; re-launchable non-destructively from `Settings → General`):

1. **`1. Language & Theme`:** Pick `UiLocale`, `GameDataLocale`, built-in theme preset, and UI Scale/Density with immediate live preview.
2. **`2. Inventory Source & Live Check`:** Choose `None`, `LiveMemory` (with read-only safety summary), `InventoryFile`, or `AlecaFrame`. Runs live `TelemetryHealth` checks (`5 s` poll + **"Test Now"** + Linux `PROTON_LOG=1` / `ptrace_scope` hints). **Always allows clicking Next/Finish even when Warframe is closed.**
3. **`3. Overlays & Capture Permissions`:** Compact placement/scale preview canvas + one-click Linux PipeWire ScreenCast permission grant when portal capture is required, surfacing active `Overlay Health` tier (including GNOME `Companion HUD` guidance).
4. **`4. Ready & Next Steps`:** Crisp **Quick Start Checklist** (direct buttons to `Inventory`, `World`, `Market` sign-in, and `Overlay Studio`, plus shortcuts `Ctrl+K` / `F6`–`F9`), persisting `setup_completed = true` in `config.toml`.
