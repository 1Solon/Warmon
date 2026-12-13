# Views Spec: Market, Market Analysis, Stats & Wiki

These four trading, economy, and reference views build on [GLOSSARY.md](../../GLOSSARY.md), [ADR-0003](../adr/0003-dual-sqlite-storage-and-persistence-boundary.md), [ADR-0004](../adr/0004-standalone-sync-hybrid-wfm-client-and-rate-budget.md), and [ADR-0006](../adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md). All heavy table projections, FIFO calculations, and `FTS5` searches execute off the GPUI render thread via stale-while-revalidate `Arc<Projection>` snapshots (`120 ms` text debounce, immediate filter/sort clicks).

## 1. Market (`Route::Market`)

- **Access & Sub-Tab Layout (`5` sub-tabs + collapsible right-hand `OrderBookPanel` splitter):**
  - `Browse` and `Alerts` operate fully **logged out** using strictly public upstream endpoints.
  - `Sell`, `Buy`, and `My Rivens` require `warframe.market` authentication; when logged out, render an inline native Sign-In card (with guided manual browser-JWT import fallback whenever `NetworkHealth` reports a Cloudflare Turnstile challenge).
  - **Presence Bar:** Mirrors the titlebar WFM status selector (`Ingame` / `Online` / `Invisible` + timed **Presence Hold** countdown via `ClockSlice`, synced over `WfmSocket` across restarts). Auto-ingame while Warframe runs and Trade-to-WFM auto-close remain opt-in (`false` by default).
  - **Bulk Sell Reconciliation Banner:** When an interrupted **Bulk Sell Batch** has pending/in-flight intents in `user.db::bulk_sell_intents`, surface a top banner on `Sell` opening the shared `BulkSellWorkbench` reconciliation `Dialog`.
- **`Sell` & `Buy` Tabs (Virtualized `DataTable`):**
  - **Refresh Lifecycle:** Updates immediately on `WfmSocket` order-invalidation events, refreshes on window focus and manual click, and runs a `30 s` fallback `/v2/orders/my` poll **only while `Market` is visible**.
  - **Filters & Sorts:** Free-text item search, Visibility (`All` / `Visible` / `Hidden`), and on `Sell` a **Backing Status** filter (`All` / `Over-listed` / `Safety Warning` / `Backed`). Sort by `Name`, `My Price`, `Market Best`, `Price Delta vs. Market`, `Quantity`, and `Updated At`.
  - **Inline & Single-Row Actions:** Visibility eye toggle, inline click-to-edit Platinum & Quantity, one-click **Close 1 Trade** (submitting `POST /v2/order/{id}/close` with `per_trade.unwrap_or(1)` and re-fetching `/v2/orders/my`), and full `OrderEditor` `Dialog` for rank, subtype, `per_trade`, and Ayatan stars.
  - **Live Inventory-Backing Warnings (`Sell` only, when an `InventorySource` is active):**
    - **Danger (Red):** Listed order quantity exceeds raw owned **Inventory Holdings** (or `0` owned).
    - **Warning (Amber):** Raw owned inventory covers the listing, but fulfilling it would breach the player's **Safe-to-Sell** **Safety Reservation**.
  - **Multi-Select & Bulk Operations:** Checkbox + Shift-range selection unlocking bulk **Show / Hide**, bulk **Delete** (with confirmation), **Bulk Reprice**, and **Sync Quantities to Inventory**.
  - **Bulk Reprice `Dialog` (`RepriceOrders`):**
    - Strategies: *Undercut lowest in-game by `N` plat*, *Match lowest in-game*, *Match 2nd-lowest in-game*, *Match 48h `wa_price`*, or *Relative `±N` plat / `±%`*.
    - **Reference Prices & Self-Exclusion:** Reuses cached `/v2/orders/item/{slug}/top` fresher than `2 min`, fetching stale selected slugs at `P0` with a progress bar before rendering the preview. **Always excludes the player's own `Market Slug`** when computing competitor prices, and normalizes bulk listings by `unit_platinum = platinum / per_trade`.
    - **Guardrails & Dry-Run:** Enforces mandatory **min-price floor** (for `Sell`) or **max-price ceiling** (for `Buy`) so single troll listings cannot tank repriced orders. Displays a full before/after diff table before submitting sequentially at `P0`, halting cleanly on cancel or global `429` gate.
  - **Sync Quantities to Inventory `Dialog` (`Sell` tab):**
    - Computes a dry-run diff comparing active `Sell` orders against **Safe-to-Sell** sellable quantities by default (opt-in toggle for *Raw owned quantity*).
    - **Cap-Only & Hide-Zero Defaults:** By default only reduces over-listed orders (opt-in toggle to also raise quantity) and **hides (`visible = false`)** orders whose target quantity reaches `0` (opt-in toggle to delete instead). Applies approved changes sequentially at `P0`.
- **`My Rivens` Tab:**
  - Virtualized list/table of `wfm_my_riven_contracts` with decoded **Riven Grade** (`S..F`), 44bananas **Roll Tier**, buyout/bid badges, an **Inventory Match Warning** when a listed **Riven Contract** no longer matches any owned **Riven** in `user.db::inventory_rivens`, and quick visibility toggle, `RivenDetail` / edit, and close (`PUT /v1/auctions/entry/{id}/close`) actions.
- **`Browse` Tab & Ayatan Endo/Plat Browser:**
  - `FTS5`-backed **Market Item** search (`catalog_search_fts`) + category/tag chips; selecting an item loads its live book into the right-hand `OrderBookPanel`.
  - **Price History Placement:** `OrderBookPanel` includes a **`Statistics` tab** rendering 48h / 90d / All-Local OHLC, median, and volume charts (backed by `/v1/items/{slug}/statistics` merged permanently into `user.db::wfm_price_history_daily`), with an **"Expand Chart"** button opening a larger centered `Dialog` and the same component embedded inside the `ItemDetail` `Sheet`.
  - **Ayatan Endo/Plat Sub-Mode:** On-demand full order-book fetch (`/v2/orders/item/{slug}`, `5 min` cache, ~10 sculptures / `~4 s` within the `2.5 req/s` budget) so listings can be filtered accurately by `amberStars`/`cyanStars`. Ranks live sellers by **Endo per Platinum** with a **Filled (max stars)** vs. **Empty** toggle, an optional *"Include Amber/Cyan star cost"* adjustment, and one-click `/w` whisper copy.
- **`Alerts` Tab (Popoutable Whole View, `720×520` min):**
  - Supports three **Market Alert** rule kinds stored in `user.db::market_alert_rules` (strictly `P2` scheduler priority; pauses cleanly offline or under Cloudflare/`429` gates with a visible status pill; hands off delivery channels/sounds/webhooks to [08-notifications-audio-and-webhooks.md](./08-notifications-audio-and-webhooks.md)):
    1. **Item Alert** (`>= 5 min` floor via `/v2/orders/item/{slug}/top`): **Market Variant**, side (`sell`/`buy`), trader status (`ingame` default or `ingame + online`), price threshold (`<= max_plat` or `>= min_plat`), optional `min_qty` and `max_per_trade`.
    2. **Riven Contract Alert** (`>= 15 min` floor via `12 req/min` `/v1/auctions/search` sub-bucket): weapon slug, listing type (`direct_sell` / `auction` / `any`), `max_buyout_plat`, optional positive/negative stats, polarity, max rerolls, **or** `min_endo_per_plat` threshold.
    3. **Baro Alert** (`0` extra WFM calls): watchlist of **Catalog Items** / **Market Slugs** firing once per Baro visit when live **World State** lists a match.
  - **Deduplication & Hit History:** Deduplicates via `market_alert_seen` on `(rule_id, listing_or_visit_id, price)` so unchanged listings never re-spam across polls. Provides a **Hit History** pane (`market_alert_hits`) with `/w` copy, open-on-WFM, and jump-to-`Browse`, plus **Test Fire** and validated JSON export/import (`2 MiB` cap, ` (Imported)` suffix).

## 2. Market Analysis (`Route::MarketAnalysis`)

- **Structured Section Dashboard & Date Scope:**
  - Single scrolling view with user-toggleable/reorderable sections saved in `workspaces.toml`. Three curated popout sections (`360×280` min): **Market Pulse & Movers**, **Time Charts**, and **Top Sold & Bought Items**.
  - **Date Presets & Local-Timezone Bucketing:** Presets `Today`, `7d`, `30d`, `90d`, `YTD`, `1Y`, `All Time`, and `Custom (Start..End)`. All range boundaries and chart buckets group by the **user's local calendar date** while reading UTC `occurred_at_ms` from the unbounded SQLite **Trade Ledger**.
- **FIFO Cost Basis & Realized P&L Accounting (`warmon-domain` pure projection):**
  - **Full-History FIFO Lot Construction:** Build chronological **Cost Lots** from the earliest recorded trade in `user.db` up to the selected range's end date, then report realized P&L strictly for sales occurring **inside** the selected date range.
  - **Matched Flips vs. Farmed/Unmatched Sales:** Clearly separate:
    1. **Total Net Plat Flow** (`sum(plat_gained) - sum(plat_spent)` in range),
    2. **Matched Flip P&L** (sales matched against prior FIFO **Cost Lots**, reporting cost basis, realized profit, and true ROI %), and
    3. **Unmatched / Farmed Sales** (sales with no prior purchase lot, reported separately so farmed drops never distort flip ROI %).
  - **Lot Key & Multi-Item Allocation:** Key **Cost Lots** by **`Market Variant`** (`(market_slug, mod_rank, subtype)`, falling back to normalized `item_name` when `market_slug IS NULL`). For multi-item platinum trades, allocate platinum proportionally to cached WFM median prices when every traded item has a cached price, falling back to equal per-unit allocation otherwise; pure item-for-item swaps (`0` plat) create `0p` lots.
- **Standalone `Market Pulse` & Local Movers:**
  - Pairs live **`Market Pulse`** (`GET /v2/orders/recent`, manually refreshable + throttled refresh only while visible) with **`My Tracked & Owned Movers`**, ranking owned and traded **Market Variants** by 7d/30d price change % and volume from local `wfm_price_snapshots` and `wfm_price_history_daily`.
- **`Worth Today` Valuation:**
  - Presents two lenses using current cached `live_min_sell` / `median_48h` (skipping unresolved `market_slug IS NULL` lines):
    1. **Sold vs. Today** (compares historical sale prices against today's market), and
    2. **Open FIFO Lots — Unrealized Value** (values still-open purchase **Cost Lots** at today's market).
  - Includes an explicit **"Refresh Prices for Top Shown Items"** action queued at `P1`/`P2`.
- **Item Type Rollup, Category Overrides, Top Partners & Year-over-Year:**
  - Rolls up volume and plat by standard item category with a persistent per-item **Category Override Editor** stored in `user.db::user_pins`.
  - **Top Trade Partners** summary and **Year-over-Year Comparison** (empty state with 1-click **"Import History"** CTA when `< 2` calendar years exist; defaults to *Current YTD vs. Prior-Year Same-Period YTD* once `>= 2` years exist).
- **Searchable, Editable Virtualized Trade Ledger & Import/Export:**
  - Virtualized `DataTable` filtered by free text, `trade_type`, `source`, `Order Match` status, and an **`Unresolved Items Only`** chip.
  - Supports **Manual Trade Entry** (`source = 'manual'`), row deletion, and **`AnalysisRowEditor`** — stamping `edited_at_ms` (protecting the row from `Import Batch` rollback per [07-import-export-and-privacy.md](./07-import-export-and-privacy.md)) and providing `FTS5` autocomplete to **re-link unresolved items** to a canonical **Catalog Item** / **Market Variant**.
  - Toolbar hosts two-phase GDPR/AlecaFrame import (with `Import Batch` rollback drawer) and RFC-4180 formula-neutralized CSV/JSON export (`include_partner_names` defaulting to `false`).

## 3. Stats (`Route::Stats`)

- **`Tracking` Sub-Tab (`user.db::daily_wealth_snapshots`):**
  - **Automatic Snapshot Capture:** Every successful **Inventory** sync upserts today's `day_local` row in `daily_wealth_snapshots`. `inventory_value_plat` uses the user's configured Inventory Value Strip scope strictly from cached **Price Snapshots**.
  - **Session Summary Strip & Customizable Resources:** Current balances and Today's Delta across core currencies (`Platinum`, `Credits`, `Endo`, `Ducats`, `Aya`, `Vitus Essence`), `Estimated Inventory Value`, `Mastery XP`, `Relics Opened`, `Daily Trades`, and any user-selected extra resources (`extra_resources_json` via **Resource Picker**).
  - **Dual-Series Charts & Multi-Day Gap Honesty (Popoutable Section, `360×280` min):** Renders absolute value line + daily delta bars over `7d / 30d / 90d / 180d / 365d / All` with an expandable centered chart modal supporting `Left`/`Right` keyboard cycling across metrics. Across multi-day play gaps, the absolute line connects observed points cleanly while delta bars render **only** on recorded snapshot days, displaying `"vs. <prior date> (N days prior)"` in hover tooltips.
  - **Anti-Double-Count Sourcing:** Computes `Daily Trades` directly from `user.db::trades` for dates on or after the earliest recorded `trades` row (or per-day `max(trades_table_count, snapshot_trades_count)`); increments `Relics Opened` from live `TelemetryReducer` relic-completion events alongside historical imported counts.
  - **Collapsible Recent Trades Rail & Import/Export:** Right-hand virtualized **Recent Trades Rail** + toolbar actions for AlecaFrame Stats/Trades import (defaulting to *"Fill missing days only"*) and Daily Wealth CSV/JSON export.
- **`Personal` Sub-Tab (**Personal Profile**, `user.db::profile_codex_state`):**
  - Scoped to **Account Career Stats** (time played, mission completed/quit/failed rates, kills/headshots/melee/accuracy, ciphers/revives/deaths, clan & MR summary) and a native **Equipped Loadout Showcase** (Warframe, Primary, Secondary, Melee, Companion, Archwing, Focus School, cosmetic names & tint swatches — no 3D WebGL renderer).
  - Serves cached `profile_codex_state` immediately offline, soft-refreshing `getProfileViewingData.php?playerId=<accountId>` at most once per `15 min` on view visit (plus an explicit **Refresh Profile** button). When `InventorySource` is file-based or `None`, renders an inline manual `accountId` input.

## 4. Wiki (`Route::Wiki`)

- **Three Search Modes (`Item`, `Place`, `Enemy`) & `FTS5` Query Contract:**
  - Powered off-thread (`120 ms` debounce) by `cache.db::drops_search_fts` and `catalog_search_fts` (supporting both English and `GameDataLocale`) overlaid with bundled Dojo Research (`dojoResearch.json`) and quest/vendor acquisition overrides.
  - **Query Floor & Result Cap:** Free-text queries require `>= 2` characters (unless a Saved Search or source-kind filter is active), returning up to **200 grouped top entities** ranked `exact match → prefix match → BM25 relevance`, with a clear *"Showing top 200 matches — narrow your search"* banner when truncated.
- **Mode Layouts & Live Bounty Cross-Reference:**
  1. **`Item` Mode:** Grouped by **Catalog Item** (localized name, category badge, Owned/Mastered pills when inventory is loaded, cached WFM quick price if tradable, external Wiki button) with **Drop Sources** sorted highest-chance-first across Missions, Relics (Vaulted badge + Intact→Radiant chances), Bounties (**Active Now** badge + live `ClockSlice` countdown when matching current **World State**), Enemies, Dojo Research, and Quests/Vendors.
  2. **`Place` Mode:** Grouped by mission node, bounty tier, or relic, displaying Rotation `A`/`B`/`C` reward tables, **Active Now** bounty highlights, and the **Enemy Spawn Panel**.
  3. **`Enemy` Mode:** Displays enemy faction, **Codex** scan progress (`scanned / required` when **Personal Profile** is loaded), spawn nodes/planets, and drop table with exact probabilities.
- **Filters, Saved Searches, Deep Links & 100% Offline Parity:**
  - Quick filters: *Hide Vaulted Relics*, *Active Bounties Only*, and source-kind chips (`Missions`, `Relics`, `Bounties`, `Enemies`, `Dojo`, `Quests`).
  - Per-mode **Saved Searches (`★`)** persisted in `user.db::user_pins`.
  - External links target exclusively **`https://wiki.warframe.com/w/<Title>`**.
  - Clicking rows opens the unified right-hand `Sheet` (`ItemDetail`, `RelicDetail`, or `EnemyDetail`) with one-click deep links to `Route::Foundry`, `Route::Relics`, and `Route::Market` (`Browse`); clicking an **Active Now** bounty badge jumps directly to `Route::World` (Bounties section).
  - Works **100% offline** from `cache.db` + bundled seed, gracefully omitting only the live **Active Now** bounty badge when **World State** is offline or stale.
