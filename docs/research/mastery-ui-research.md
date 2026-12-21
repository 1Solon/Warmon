# Research: "What's Easiest to Level Up Next" UI Patterns for WarMon Mastery

Research across Warframe companion apps, cross-game progression trackers, and WarMon's own design language to guide the visual redesign of the **Mastery** view around its core job: **drawing players straight toward what is easiest to level up next**.

## 1. Warframe Ecosystem Benchmarks

### AlecaFrame — *Mastery Helper*
- **Source**: [AlecaFrame Docs (`alecamaracm/AlecaFrame-Docs`)](https://github.com/alecamaracm/AlecaFrame-Docs/blob/main/docs/features/mastery-helper.md) + live screenshot (`MasteryHelper.webp`), r/Warframe community feedback.
- **What works visually**:
  - **Calm, bar-free summary cards**: Top MR number + sigil + single wide XP bar, followed by 3 plain-text summary tiles (*Game Content*, *Star Chart*, *Intrinsics*) showing only `%` and `done/total`—no nested mini progress bars inside the summary cards.
  - **Immediate action focus**: Directly below sits `"Best ways to level up mastery:"` with 3 compact mode toggles (*Easy*, *From relics*, *With platinum*) right-aligned on the same header line.
  - **Scannable 2-column action cards**: Portrait + `+XP` badge on the left, title + one key metric in the center (`Level 11/40`, or `82.37% [relic] · 6 [plat]`), and right side showing either `✓ Owned` or circular component indicators (green = owned, gray = missing).
- **Gaps noted by players**:
  - No MR-up projection showing whether Easy items alone reach the next rank.
  - No "crafting ingredient trap" warning when an MR fodder weapon is needed to build another weapon later.
  - Splits mastery browsing across two separate top-level tabs (*Mastery Helper* vs. *Foundry*).

### WFHelper — *Mastery View*
- **Source**: [WFHelper (`WFHelper/WFHelper`)](https://github.com/WFHelper/WFHelper) `MasteryView.svelte`, `MasteryRoadmap.svelte`, `MasteryPlanner.svelte`.
- **What works functionally**:
  - **8-tier Easy access ladder** (`Owned → Gild → Claimable → Building → Can Build → Parts in Foundry → Craft Parts → Market Credit BP`)—far more granular than AlecaFrame's flat Easy list.
  - **MR Projection** (`Current XP + Claimable Foundry XP → MR+1`) and **XP-per-Platinum** value ranking.
  - **Mastery Plan** pinned queue with shared-pool combined material shortfalls and auto-unpin on mastery.
- **What adds visual weight**:
  - Leading with `Collection` + 5 equal sub-tabs + 4 KPI cards + collapsible breakdown pushes actionable recommendations far down the screen.

### FrameHub & FrameDex
- **Source**: `framehub.paroxity.net`, `framedex.net`, r/Warframe UX threads.
- **Takeaway**: **Inversion by default** (hide mastered items automatically) and minimal chrome let players scan dozens of unmastered targets per viewport. Purely manual checklists fail on maintenance, which WarMon's automated sync already solves.

## 2. Cross-Game "Easiest Next" Progression Benchmarks

### Braytech (*Destiny 2* — "Almost Complete / Closest to Completion")
- Uses sharp, game-faithful architectural geometry (closest to WarMon's `Inventory` view).
- Highlights near-finished items (≥75% or 1 step remaining) with a thin high-contrast left accent strip while letting distant items visually recede.

### Destiny Recipes (*Destiny 2* — "Checklist & Power Prep")
- Frames the page around **closing the gap to the next concrete milestone** using a stacked progress bar (current progress + ready gains) and collapses completed work automatically so the user's eye lands strictly on the path of least resistance.

### TrueAchievements / PSNProfiles / Data for Azeroth ("Easiest Achievements / Mounts")
- Rejects chunky hero cards and excessive vertical padding in favor of **tight horizontal rows** with aligned telemetry columns (effort/source, completion odds or cost, reward) and one-click sorting by friction.
- Uses **muted/positive tones** for easy wins and reserves high-contrast gold/amber strictly for the primary milestone or warnings—never rainbow badges on every row.

### Companion App UX & Motivation Patterns
- **Zeigarnik Effect (Open Loops)**: Items already at 19/30, 34/40, Claimable, Ungilded, or 3/4 Prime parts create the strongest pull to finish; surfacing *exact remaining action* ("Claim in Foundry", "Gild at Onkko", "1 part left · 84% in 6 relics") beats abstract status labels.
- **Progressive Disclosure**: Keep full catalog browsing (*Collection*), *Codex*, and *Incarnon* one click away without giving them equal visual weight to the primary *"What should I level next?"* surface.
- **Crafting Ingredient Trap Warning**: A subtle indicator when a weapon is required to craft another weapon prevents players from selling MR fodder too early.

## 3. Alignment with WarMon's Actual Visual Language (`inventory.rs`)

WarMon's flagship [inventory.rs](file:///C:/Users/Solon/.t3/projects/warmon/crates/warmon-ui/src/views/inventory.rs) aesthetic differs sharply from bubbly web-card dashboards:
- **Sharp square geometry** (`0–2px` corners, hairline `1px` borders, edge-to-edge `1fr` grids with tight uniform gaps).
- **Whisper-quiet dark monochrome surfaces** (`#060910` / `#0a0e17` / `#101219`), reserving Orokin gold (`#d4a843`) strictly for the active tab, MR rank, and primary call-to-action—zero rainbow pill clutter.
- **Flat hierarchy**: One compact title + right-aligned metric callouts (with official Warframe icons), one sleek toolbar row, then immediately dense actionable content.
- **Plain-text summary numbers** (AlecaFrame-style) instead of nested boxes-inside-boxes or rows of mini progress bars.

## 4. Recommended Visual Patterns to Choose From

1. **AlecaFrame-Native Sharp Grid**: Matches WarMon's `Inventory` sharp-square aesthetic + AlecaFrame's calm bar-free top strip (MR bar + 3 plain-text tiles) + `"Best ways to level up"` 2-column sharp action cards with exact verb cue (`Claim`, `Gild`, `Level 19/30`, `84% · 6 relics`, `14p`).
2. **Stacked Next-Rank Focus + Triage Rows**: Frames the top bar around `MR N → MR N+1` with a stacked XP bar (`Earned` + `Ready Now`), followed by tight PSNProfiles/Braytech-style horizontal rows grouped by friction (`Zero Effort` → `Build Now` → `Crack Relics` → `Buy Cheap`) with left-edge proximity accents.
3. **3-Lane Comparison Board**: Minimal MR header + 3 sharp side-by-side vertical columns (`Ready Now` | `From Relics` | `With Platinum`) so you compare all three friction paths simultaneously without switching modes.
