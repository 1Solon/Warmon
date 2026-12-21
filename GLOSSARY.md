# WarMon

WarMon is a standalone desktop companion for Warframe players that tracks inventory, progression, live in-game missions and runs, item valuation, and `warframe.market` trading.

## Language

### Catalog & Game Data

**Catalog Item**:
A static game entity defined by Warframe—such as a Warframe, weapon, mod, arcane, blueprint, relic, resource, or cosmetic—identified by its **Internal Path**.
_Avoid_: uniqueName, gameRef, ItemType, game item

**Internal Path**:
The canonical normalized Warframe asset identifier for a **Catalog Item**, stripping storefront path prefixes so catalog entries, inventory records, and market mappings refer to the same entity.
_Avoid_: uniqueName, gameRef, ItemType, asset path

**Drop Source**:
A mission rotation, enemy, bounty, relic tier, or clan research location where a **Catalog Item** can be obtained, together with its drop chance.
_Avoid_: drop table row, loot entry

**Relic**:
A Void Relic **Catalog Item** that opens into one of six reward tiers whose drop probabilities shift across refinement levels (Intact, Exceptional, Flawless, Radiant).

**Ducatonator**:
The ratio of expected Ducats to expected Platinum for a **Relic** or tradable Prime part, used to rank optimal Ducat-farming targets.

**World State**:
The live, time-bound state of the Warframe universe, including planetary day/night cycles, Void Fissures, Invasions, Baro Ki'Teer visits, Sorties, Archon Hunts, Nightwave acts, Circuit rotations, and Arbitration schedules.

**Checklist Task**:
A recurring or live-ops Warframe activity tracked on the Dailies board—built-in, dynamic Nightwave or Alert, or user-defined—carrying a target count and optional **Inventory**-derived progress.
_Avoid_: daily pin, tracker item, chore

**Reset Window**:
The UTC clock boundary or live **World State** expiry/activation key that scopes a **Checklist Task**'s progress so completions automatically clear on rollover.
_Avoid_: period key, reset key, cycle bucket

### Inventory & Progression

**Inventory**:
The player's current account-wide collection of **Inventory Holdings**, currencies, **Rivens**, pending Foundry builds, syndicate standings, and Mastery progress.
_Avoid_: account dump, save file

**Inventory Holding**:
An owned stack of a **Catalog Item** or a single unique owned instance (such as a specific Warframe, leveled mod, arcane, or weapon) inside the player's **Inventory**.
_Avoid_: owned item, inventory entry, stock

**Inventory Baseline**:
The most recent complete raw **Inventory** snapshot captured from the game or an import, used to compute exact reward diffs and lossless exports.
_Avoid_: raw dump, last sync

**Personal Profile**:
A player's public progression summary covering Star Chart and Steel Path node completion, Railjack and Drifter Intrinsics, **Codex** scan counts, and equipped loadouts.
_Avoid_: profile viewing data, account stats

**Codex**:
The in-game encyclopedia tracking how many scans a player has completed for each enemy and object against its scan requirement.

**Mastery Roadmap**:
The automated set of prioritized recommendations for gaining Mastery Rank across three modes—Easy (8-tier gear ladder plus missing Intrinsics), From Relics (joint drop probability from owned **Relics**), and With Platinum (lowest missing-part cost from cached **Price Snapshots**).
_Avoid_: Mastery Helper, recommendations tab

**Mastery Plan**:
The player's persistent pinned queue of unmastered **Catalog Items** to craft and level next, aggregating combined material shortfalls across shared **Inventory Holdings** and feeding **Safe-to-Sell** and **Relics** protections.
_Avoid_: planned list, mastery wishlist, pinned goals

**Partially Mastered**:
A Rank-40 **Catalog Item** (such as a Kuva, Tenet, or Coda weapon, Necramech, or Paracesis) leveled to Rank 30–39 that still yields remaining Mastery XP through Forma overleveling.
_Avoid_: half-mastered, unforma'd

**Ungilded**:
A Rank-30 modular **Catalog Item** (such as a Zaw, Kitgun, Amp, K-Drive, or modular Companion) that has not yet been gilded and therefore grants no Mastery XP until gilded and re-leveled.
_Avoid_: unpolished, base modular

**Foundry Chain**:
The recursive tree of blueprints, sub-components, and raw resources required to craft a target **Catalog Item**, evaluated against shared **Inventory Holdings**.

### Trading & Market

**Market Item**:
A tradable listing target on `warframe.market`, identified by its canonical **Market Slug** and linked to one or more **Catalog Items**.
_Avoid_: wfmItem, urlName, market entry

**Market Slug**:
The canonical lowercase identifier for a **Market Item** or `warframe.market` user profile.
_Avoid_: url_name, urlName, item key

**Market Variant**:
The unique pricing and matching identity of a tradable item, defined by its **Market Slug**, rank (when applicable), and subtype (such as relic refinement or Ayatan star configuration).
_Avoid_: variant tuple, price key, order key

**Market Order**:
An active buy or sell listing on `warframe.market` for a **Market Variant**, specifying quantity, platinum price, visibility, and any per-trade bundle size.
_Avoid_: listing, offer

**Price Snapshot**:
A point-in-time market valuation for a **Market Variant** summarizing top live buy and sell **Market Orders** alongside outlier-filtered recent closed-sale averages.
_Avoid_: price cache, market summary

**Price History**:
The long-term daily record of closed-sale volume and price statistics for a **Market Variant**, accrued locally beyond `warframe.market`'s rolling 90-day window.

**Market Pulse**:
A real-time snapshot of recent site-wide `warframe.market` order activity paired with price and volume movers across the player's own tracked and owned **Market Variants**.

**Presence Hold**:
A timed `warframe.market` online status override (such as in-game or invisible) whose server-enforced expiration timestamp is synchronized across restarts.

**Trade**:
A completed in-game exchange of platinum and items with another player, recorded in the **Trade Ledger** from live game telemetry or historical imports.
_Avoid_: transaction, deal, swap

**Trade Ledger**:
The chronological record of all **Trades** used to track realized profit and loss, cost basis, and historical value.
_Avoid_: trade log, trade history

**Cost Lot**:
A chronological purchase quantity and unit platinum cost recorded for a **Market Variant** in the **Trade Ledger**, consumed first-in-first-out by subsequent sales to compute realized flip profit and loss separately from farmed or unmatched sales.
_Avoid_: FIFO entry, buy lot, inventory batch

**Order Match**:
The resolved association between a completed **Trade** and the **Market Order** or **Riven Contract** that fulfilled it.
_Avoid_: trade match, auto-close match

**Safe-to-Sell**:
The policy that computes how many copies of an **Inventory Holding** can be sold without violating player-configured protections (locks, built copies, equipped items, last copy, spare floor, pinned goals, unmastered recipes, and set preservation).

**Safety Reservation**:
The protected quantity of an **Inventory Holding** held back from sale by **Safe-to-Sell** rules.
_Avoid_: reserved stock, floor count

**Saved Selection**:
A named user-saved basket of **Market Variants** used to quickly re-select items in **Inventory** for valuation, sharing, or **Bulk Sell Batch** submission.
_Avoid_: selection preset, sell list

**Bulk Sell Batch**:
A multi-item selling workflow that prepares and submits a sequence of **Order Intents** to `warframe.market` with crash recovery and reconciliation.
_Avoid_: workbench job, mass sell

**Order Intent**:
A single recorded `warframe.market` order creation or update inside a **Bulk Sell Batch**, persisted before submission so interrupted batches can be safely reconciled.
_Avoid_: journal entry, pending mutation

**Market Alert**:
A player-defined watch rule that triggers a notification when a **Market Variant**, **Riven Contract**, or Baro Ki'Teer offering meets price or attribute conditions.

**Daily Wealth Snapshot**:
A once-per-day record of the player's currencies, estimated **Inventory** value, Mastery XP, relics opened, and daily **Trade** totals.
_Avoid_: stats history entry, net worth log

### Rivens

**Riven**:
An owned randomized weapon mod instance in the player's **Inventory** carrying a **Riven Fingerprint**, reroll count, polarity, mastery requirement, and optional veiled challenge.

**Riven Fingerprint**:
The decoded set of positive buffs, optional curse, and fixed-point roll intensities that determine a **Riven**'s stats across weapon variants and ranks.
_Avoid_: upgrade fingerprint, riven seed

**Riven Grade**:
A letter grade (`S` through `F`) measuring how closely each stat on a **Riven Fingerprint** rolls toward its theoretical maximum for that weapon variant.

**Roll Tier**:
A community meta-evaluation (`Great`, `Good`, `OK`, `Bad`) classifying whether a **Riven**'s combination of positive stats and curse fits its weapon.
_Avoid_: good roll rating

**Riven Contract**:
A `warframe.market` listing for a **Riven**, whether offered as a direct buyout or an open bid.
_Avoid_: riven auction

### Runs & Telemetry

**Telemetry Event**:
A normalized real-time signal parsed from Warframe's log or debug output—such as a mission end, relic reward screen, riven reroll, or completed **Trade**.
_Avoid_: log event, debug trigger

**Mission Run**:
A completed or aborted Warframe mission whose positive item, credit, and Endo rewards were captured by diffing the **Inventory** immediately after mission end.
_Avoid_: mission reward entry, EOM diff

**Arbitration Run**:
A host-recorded Arbitration mission parsed from game logs with rotation count, active duration, enemy saturation, drone kills, and **Vitus Luck** statistics.

**Vitus Luck**:
A statistical comparison of actual Vitus Essence earned in an **Arbitration Run** against expected drops from drones and rotation rewards, expressed as mean, standard deviation, and percentile.

**Profit-Taker Run**:
A host-recorded Profit-Taker heist parsed from game logs with flight duration and four-phase shield, leg, and pylon split timings.

### Overlays & Alerts

**Overlay**:
A transparent, always-on-top, click-through in-game window—such as Relic Rewards, Relic Planner, Riven Scanner, Arbitration Summary, or Trade Toast—triggered by **Telemetry Events** or hotkeys.

**Overlay Role**:
One of WarMon's six distinct HUD presentations—Relic Rewards, Relic Planner, Riven Left, Riven Right, Arbitration Summary, or Trade Notification—each with its own trigger lifecycle, **Overlay Anchor**, and field visibility settings.
_Avoid_: overlay type, HUD slot, window key

**Overlay Anchor**:
A game-window-relative normalized position and edge or corner reference point that keeps an **Overlay** aligned across monitor switches, resolution changes, and display scaling.
_Avoid_: saved bounds, overlay coordinates

**Interactive Unlock**:
A temporary mode toggled by hotkey that switches visible **Overlays** from click-through to clickable and draggable until explicitly re-locked or Warframe regains focus.
_Avoid_: edit mode, overlay unlock, drag mode

**Companion HUD**:
The unified fallback **Overlay** window used on desktop environments that cannot host positioned always-on-top HUD surfaces, auto-switching across active **Overlay Role** content on a secondary monitor or user-pinned window.
_Avoid_: fallback window, GNOME mode

**Overlay Health**:
The live capability and readiness summary reporting which overlay presentation, screen capture, and global hotkey tiers are active on the current desktop alongside any user-actionable warnings.
_Avoid_: overlay diagnostics, capture status

**Notification Source**:
One of WarMon's six routable alert origins—**World State**, Arbitration Schedule, Whispers and `warframe.market` DMs, Trade Toasts, **Market Alerts**, and Saved Inventory Selections—each independently configurable across delivery channels.
_Avoid_: alert type, channel kind

**Quiet Hours**:
A player-configured daily local-time window during which desktop notifications and audio alerts are suppressed while events continue to be recorded in **Notification History**.
_Avoid_: DND schedule, sleep window

**Notification History**:
The rolling in-app record of fired alerts and system notices, browsable from the titlebar bell with category filters and click-to-navigate actions.
_Avoid_: alert log, toast history

**Webhook Target**:
A named outbound HTTPS destination (Discord or generic JSON) with its own subscribed **Notification Sources** and protected endpoint URL.
_Avoid_: webhook channel, hook config

### Navigation

**Sidebar**:
The app's main navigation panel: a flat list of **Nav Entries**, with Settings pinned below it. Its width, order and collapsed state belong to the active **Workspace**.
_Avoid_: nav bar, menu, drawer

**Rail**:
The **Sidebar** collapsed to an icon-only strip, reached with the collapse control or by dragging the **Sidebar** narrower than its expanded minimum.
_Avoid_: mini sidebar, collapsed nav

**Nav Entry**:
One row of the **Sidebar** that opens a top-level view; Settings is a **Nav Entry** pinned below the list.
_Avoid_: tab, nav item, menu item

**Workspace**:
A named user-saved arrangement of **Sidebar** configuration, view layouts, filter bars, and pinned popout windows.

### Imports, Exports & Privacy

**Import Batch**:
A staged or committed bulk ingestion of external records—such as historical GDPR **Trades**, legacy AlecaFrame exports, or `EE.log` runs—tracked with preview classifications and rollback identity.
_Avoid_: import job, upload batch

**Diagnostic Bundle**:
A privacy-sanitized troubleshooting archive containing application logs, health diagnostics, and environment metadata, stripped of secrets, user databases, and player identifiers.
_Avoid_: debug zip, log dump, bug report

**User Backup**:
A portable archive of a single account's irreplaceable data—including personal history, preferences, **Workspaces**, themes, and optional run logs—excluding rebuildable caches and stored credentials.
_Avoid_: profile export, full dump
