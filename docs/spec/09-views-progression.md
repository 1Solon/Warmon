# Views Spec: Inventory, Foundry, Mastery, Relics & Rivens

All five progression and valuation views build on [GLOSSARY.md](../../GLOSSARY.md) and ADRs [0001](../adr/0001-workspace-crate-architecture-and-headless-seam.md)–[0006](../adr/0006-gpui-reactive-shell-native-theming-and-fluent-i18n.md), computing all heavy filtering, sorting, valuation, chain-buildability, DP, EV, and grading projections off-thread in `warmon-domain` via stale-while-revalidate `Arc<Projection>` snapshots (`120 ms` search debounce; immediate filter/sort response).

## 1. Inventory View (including Embedded Resources & Bulk Sell Workbench)

- **10-Tab Taxonomy & Presentation:**
  - Tabs: `Everything` (with toggleable `Resources` chip), `All Parts`, `Relics`, `Mods`, `Arcanes`, `Full Sets` (with `Incomplete Sets` sub-toggle), `Equipment`, `Pets`, `Resources`, and `Misc`.
  - `Grid` (`CardGrid`) / `List` (`DataTable`) view toggle over virtualized rows, paired with a collapsible right-hand `OrderBookPanel` resizable splitter.
  - **10 Advanced Filters:** Order Placed, Mastered, Has Spares (`sellable > 0`), Vaulted, Part Type, Favorite/Locked, Equipped, Leveled Up (`mod_rank > 0`), Min Platinum, Min Amount.
  - **7 Sort Modes:** `Name`, `Platinum`, `Ducats`, `Amount`, `Ducatonator`, `Complete Sets`, `Missing Parts`.
  - **Interactions:** Single-click selects the row/card and loads its `Market Variant` into `OrderBookPanel` (when open); `Ctrl+Click` toggles selection and `Shift+Click` selects a range; double-click (or info icon) opens `ItemDetail` `Sheet`; right-click context menu exposes `Open Details`, `Create / Edit WFM Order` (`OrderEditor` Dialog), `Add to Bulk Sell`, `Toggle Lock`, `Pin to Foundry / Mastery Plan`, `Add to Saved Selection`, and `Copy Name`.
- **Standalone Valuation & Value Strip:**
  - Price basis resolves **fresh `wa_price_48h` → fallback `live_min_sell`** (from `/v2/orders/item/{slug}/top`), showing active basis and timestamp on hover.
  - Unhydrated items display `—` (never `0p`) and sort below priced items in descending `Platinum` order.
  - **Value Strip** shows both *In-View* and *Total Portfolio* Platinum & Ducats with a **Prime-only vs. All-Tradables** scope toggle, configurable min-plat floor, and an explicit `"N unpriced"` badge with one-click **`Hydrate Visible`** (`P1`) / **`Hydrate Owned`** (`P2`) triggers.
- **`Full Sets`, `Incomplete Sets` & `Pets`:**
  - `Full Sets` shows assemblable complete sets (`min(floor(owned_part / qty_in_set))`) alongside **Full Set WFM Price vs. Sum-of-Parts WFM Price** (highlighting arbitrage when parting out beats selling the set).
  - `Incomplete Sets` sub-toggle sorts by fewest missing parts (tie-break: lowest estimated cost-to-complete), rendering owned/missing part chips and cost-to-complete.
  - `Pets` renders read-only **Pet Genetics** trait cards (breed, fur pattern, ears/tail, colors, energy color, build/size parsed against bundled `petTraits.json`) with a one-click copyable imprint summary.
- **`Safe-to-Sell` 8-Rule Engine & Override UX:**
  - Composes all 8 rules by `max` floor clamped to owned total (`lock`, `built`, `equipped`, `lastCopy`, `spare`, `pinnedGoal`, `unmasteredRecipe`, `setKeep`), plus a toggleable **`protect_leveled = true`** sub-option protecting `mod_rank > 0` mods and arcanes by default so unranked `mod_rank == 0` duplicates sell safely.
  - `setKeep` protects **loose Prime parts** from breaking a complete set while allowing explicit **Full Set** sales from `Full Sets` / Bulk Sell (still respecting `lock`, `built`, and `unmasteredRecipe`).
  - Each item displays a compact `Safe (N)` / `Reserved` badge whose hover/click popover lists the winning rule and every active rule floor, with inline one-click `Lock` toggle and per-item `Spare` / `Set-Keep` overrides (`user.db::safety_item_overrides`, mirrored in `ItemDetail` `Sheet`).
- **Named `Saved Selection`s & `BulkSellWorkbench` Dialog:**
  - **Named `Saved Selection`s** (`user_pins`, `kind = 'saved_selection'`) store named baskets of `Market Variant` keys for rapid re-selection into Bulk Sell, valuation, or manual webhook sharing (dimming entries currently at `0` stock); filter-bar presets belong to `Workspaces`.
  - **`BulkSellWorkbench`** (centered `Dialog`, openable in **preview-only mode when logged out** with an inline `"Sign in to warframe.market"` CTA):
    - Batch & per-row pricing presets (`Undercut Min Sell by N`, `Match Min Sell`, `Match 2nd Lowest`, `48h WA Price`, `Custom`) with hard integer floor `max(1, target_plat)`, batch-level **`Post as Hidden (Draft)`** (`visible = false`) toggle, and per-row `perTrade` bundle size.
    - Existing WFM sell orders for the same `Market Variant` default to **Update/Merge** (with per-row `Skip` override).
    - **Safe-to-Sell** acts as a **soft guardrail**: quantities pre-clamp to sellable stock and display an explicit warning badge if manually raised above the **Safety Reservation**.
    - **Sequential `P0` Execution & Failure Isolation:** Transitions each `Order Intent` `pending → in_flight → succeeded | failed` in `user.db::bulk_sell_intents`. Global/session errors (auth expired, Cloudflare Turnstile challenge, offline) immediately **halt the batch** leaving remaining intents `pending`; single-row validation errors mark only that row `failed` and continue.
    - **Crash-Reconciliation Banner:** Whenever startup detects leftover `in_flight` or `pending` intents, new batches are locked behind a reconciliation banner that diffs `in_flight` rows against `GET /v2/orders/my` (`reconciled`) and offers *Resume Remaining* or *Discard Remaining*.

## 2. Foundry View

- **Live Countdowns, Tabs & Search:**
  - Status tabs (`All`, `In Progress`) + 10 category tabs (`Warframe`, `Primary`, `Secondary`, `Melee`, `Archwing`, `Companion`, `Appearance`, `Gear`, `Modular`, `Misc`), `Hide Claimable` toggle (`config.toml`, showing a subtle `"N Claimable (Hidden)"` header pill), `Needs Helminth` / `Helminth Subsumed` filter (scoped strictly to **base non-Prime / non-Umbra Warframes**), `"Used in Crafting"` badge, owned-copy & mastery pills, and recursive material-name search.
  - `In Progress` cards subscribe tiny countdown leaf nodes to `UiStore::ClockSlice` (1 s tick without re-rendering surrounding rows).
- **Buildability & Depth-4 Chain Distinction:**
  - Distinct status pills: `Claimable`, `In Progress`, **`Ready to Build`** (direct parts held), **`Ready (Chain)`** (depth-4 `Foundry Chain` backtracking succeeds against cloned resource + single-use blueprint pools without double-spending shared ingredients, filterable independently), and `Not Ready`.
  - Per-ingredient `Owned` / `Blueprint` / `Missing` indicators (never falsely marking raw craftable materials like Forma/Catalysts or a root item's own blueprint as `Blueprint`).
- **Pinned Blueprints Shopping List & Recursive Crafting Tree:**
  - Collapsible right-hand shopping-list panel supporting **`1..=99` target quantity** per pinned blueprint (default `1`), aggregating net missing credits, raw resources, and sub-components across **one shared inventory pool**. Optional **auto-unpin when crafting starts or the item becomes owned** (default on, with Undo toast).
  - Clicking any blueprint opens the unified **`ItemDetail` `Sheet`** hosting the interactive **Recursive Crafting Tree** (interactive expand depth `3`, total calculation depth `5`, parallel `minBuildTime` vs. sequential `maxBuildTime`, `totalCredits`, `Owned`/`Blueprint`/`Missing` states, click-through to `Drop Source`s or `OrderBookPanel`).

## 3. Mastery View

- **Summary Strip, MR Projection, Breakdown & Archon Shards:**
  - **Summary Ring & MR Strip:** Current MR, banked/remaining XP, and **MR Projection = `Current XP + Claimable Foundry XP`** (with a hover/sub-pill readout for `In-Progress Foundry XP`).
  - **Collapsible Breakdown** (bars or rings toggle): 9 item categories + Star Chart (Normal, Junctions, Steel Path, SP Junctions) + Railjack & Drifter Intrinsics. Shows a `Profile synced <age> ago` chip + manual **`Refresh Profile`** button (`getProfileViewingData.php`) and flags when **Personal Profile** data has not been synced yet.
  - **Archon Shards Strip:** Totals by color (standard + Tauforged, equipped vs. unequipped) plus per-Warframe shard pips.
- **5 Sub-Tabs:**
  1. **`Collection`**: Virtualized `CardGrid` with category tabs + **`Incomplete Sets`** sub-tab (unmastered Prime sets with `>= 1` owned part, sorted by fewest missing parts + cost-to-complete + one-click **Pin to Mastery Plan**). Classifies Rank-40 gear (Kuva / Tenet / Coda / Necramechs / Paracesis) at Rank `30..39` as **`Partially Mastered`** (`30/40 · N XP left`) and un-gilded Rank-30 modulars as **`Ungilded`**. Hides Founder exclusives by default (`hide_founder_mastery_items = true`).
  2. **`Roadmap`**:
     - *Easy*: 8-tier priority ladder — `0: Owned (Unmastered / Partial Rank-40 XP)` → `1: Ready to Gild` → `2: Claimable` → `3: Building` → `4: Buildable` → `5: Parts Building` → `6: Craft Parts` → `7: Market Credit BP`.
     - *Relics*: Exact joint-distribution DP over owned relics (mutually exclusive single-drop transitions), defaulting to **1p Solo** owned refinements with a **1–4p Squad toggle** and a `100,000`-state safety cap (falling back to Monte Carlo if exceeded).
     - *Platinum*: Computes `masteryXpRemaining / min(fullSetPrice, sum(missingParts))` strictly from cached `Price Snapshot`s, partitioning unpriced items below a clear **`Hydrate Missing Prices (N items, ~Xs)`** action rather than auto-bursting WFM on tab open.
  3. **`Planned` (`Mastery Plan`)**: Tracks pinned goals with auto-unpin on mastery (+ Undo toast), directly feeding `Safe-to-Sell`'s `pinnedGoal` rule and `Relics`' `Contains Needed Reward`.
  4. **`Codex`**: Merges `profile_codex_state` scans with bundled `codexScanRequirements.json`; clicking opens `EnemyDetail` `Sheet`; surfaces `Refresh Profile` CTA when missing/stale.
  5. **`Incarnon`**: Tracks both Zariman native Incarnons and Duviri Circuit Genesis Adapters (installed / adapter owned / unowned), cross-highlighted against active and upcoming Steel Path Circuit weeks from `WorldSlice`.

## 4. Relics View

- **Shared Domain Engine & Filter/Sort Contract:**
  - Backed by a single pure `warmon-domain::select_relic_planner_rows` engine shared identically with the `RelicPlanner` **Overlay**.
  - Tier tabs (`All`, `Lith`, `Meso`, `Neo`, `Axi`, `Requiem`), Owned-only vs. All toggle, Vaulted/Active/Resurgence filter, `Owned > N` (`2/4/6/8/10` counted across all refinements), and **`Contains Needed Reward`** filter (fed by `Safe-to-Sell` rules, `Mastery Plan` pins, and unmastered Foundry recipes).
  - Cross-references `WorldSlice` to distinguish **`Active`**, **`Vaulted`**, and **`Resurgence (Varzia)`** badges on relic cards.
- **Quality Modes, Per-Card Pins, Squad EV & `Ducatonator`:**
  - Quality modes (`Owned`, `Intact`, `Exceptional`, `Flawless`, `Radiant`); in `Owned` mode, uses the card's pinned quality override (`user_pins`) if set, else highest owned refinement (`Radiant > Flawless > Exceptional > Intact`). Clicking a refinement chip on a card pins/unpins that override.
  - Squad size selector (`1`–`4`) computes exact order-statistic $\mathrm{EV}_N = \sum_g v_g (F_g^N - F_{g-1}^N)$ for **Platinum EV**, **Ducat EV**, and **`Ducatonator`** (`ducatEv / platEv`). **Requiem Relics** display `—` for Ducat EV and `Ducatonator` while computing exact Platinum EV.
- **Standalone Warmup, `RelicDetail` Sheet & Push to Overlay:**
  - Hydrates visible relic rewards automatically at `P1` and exposes an explicit **`Warm Owned Relic Prices`** action (`P2` with live progress indicator).
  - Clicking any relic opens the unified **`RelicDetail` `Sheet`** displaying all 4 refinement drop tables side-by-side, the `1–4p` Squad EV matrix, owned counts per refinement, clickable reward rows, and `catalog_drops` **Drop Sources**.
  - **`Push to Overlay`** explicitly commits the active filter tuple to `OverlayOrchestrator` and shows an **`Overlay Synced` / `Filters Changed — Re-Push` + `Reset`** status pill whenever desktop browsing diverges.

## 5. Rivens View & `RivenDetail` Sheet

- **`Unveiled` Sub-Tab:**
  - `Compact` / `Full` Warframe-style card toggle decoding 30-bit `Riven Fingerprint`s in `warmon-domain`.
  - Defaults multi-variant weapons on the grid to the **highest-tier owned variant** in `Inventory` (falling back to the base/highest-disposition family variant if unowned) with an explicit variant + disposition label (e.g., `Prime · 1.30×`).
  - Displays weapon, suffix, disposition, polarity, MR, rerolls, rank pips, element icons, per-stat **`S..F` Riven Grade**, 44bananas **`Roll Tier`** (`Great`/`Good`/`OK`/`Bad`, or **`?`** with tooltip when absent from 44bananas), exact **Endo Dissolve** value (with a subtle dissolve hint badge when `Roll Tier == Bad` and Endo exceeds threshold), and live WFM **`Riven Contract`** cross-match badge (`Listed: Np`).
  - Quick actions: copy in-game `[Riven]` chat tag, copy formatted `WTS` line, open `RivenDetail` `Sheet`.
- **`RivenDetail` `Sheet`:**
  - Interactive **Rank `0..8` slider** and **Weapon Variant selector** recalculating disposition, stat values, and `S..F` grades live in `warmon-domain`.
  - 44bananas **Best Attributes** chips highlighting matched positives/negatives.
  - On-demand **Similar WFM Contracts** (Jaccard % with non-matching stats struck through, `10 min` cache under the `12 req/min` Riven sub-bucket, explicit **`Deep 6-Pass Scan`** button when capped at 500 results).
  - Inline **Create / Edit / Close `Riven Contract`** workflow honoring WFM v1 auction quirks ([03-standalone-sync-and-wfm.md](./03-standalone-sync-and-wfm.md)).
- **`Veiled` Sub-Tab:**
  - Groups identified/equipped veiled Rivens by challenge with live progress bars, plus unopened `RawUpgrades` veiled stacks grouped by weapon class (`Rifle`, `Shotgun`, `Pistol`, `Melee`, `Kitgun`, `Zaw`, `Archgun`) with WFM `Price Snapshot` valuation.
- **`Riven Finder` Sub-Tab:**
  - Public WFM `/v1/auctions/search` query builder (weapon, up to 3 positive stats, 1 negative stat / Any Curse / No Curse, polarity, reroll & MR ranges, buyout range, online status), surfacing the `12 req/min` rate-budget indicator and explicit **`Deep 6-Pass Scan`** trigger on 500-capped results.
  - Grades returned contracts off-thread to expose local **`S..F` Riven Grade**, **`Roll Tier`**, and **`Endo` / `Endo-per-Plat`** badges + local post-sorting alongside WFM price sort.

## 6. No-Inventory (`InventorySource::None`) & Stale-Sync Degraded Behavior

- When `InventorySource::None` or before the first sync:
  - **`Relics`** auto-switches to `All Relics` mode, **`Mastery` → `Collection`** stays browsable as a catalog reference, and **`Rivens`** defaults directly to **`Riven Finder`**.
  - **`Inventory`**, **`Foundry`**, **`Mastery` Roadmap/Planned/Codex**, and **`Rivens` Unveiled/Veiled** display a clean empty-state card with direct CTAs (`Configure Inventory Source` → Settings / `Import inventory.json`).
- Whenever an existing **Inventory Baseline** is older than `24 h` while Warframe is not actively syncing, show a non-blocking **stale-sync banner** with a one-click refresh/import action.
