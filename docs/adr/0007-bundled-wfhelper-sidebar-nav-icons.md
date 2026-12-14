# Bundle WFHelper's Sidebar nav icons instead of fetching them at runtime

The **Sidebar** matches WFHelper's look, so its **Nav Entry** icons are WFHelper v2.1.1's own icon files, compiled into `warmon-ui` (`crates/warmon-ui/assets/nav/`, served by `WarMonAssets` layered over `gpui_kit`'s icons) rather than downloaded through `warmon-network`'s icon cache like every other game icon. Bundling means they paint on the very first frame, offline and on first launch, and they match the reference app. They are pre-scaled to 48x48 PNGs (2x the Sidebar's 24px), because GPUI shrinks images without smoothing and the 256–512px originals lost thin lines at 24px. The four entries WFHelper drew itself (Dashboard, Syndicates, Missions, Wiki) keep WarMon's own icons. WFHelper's code is MIT, but the artwork is Warframe interface art owned by Digital Extremes and is not relicensed by that MIT grant. WarMon uses it as unofficial fan content with credit, the same way it already shows wiki- and `browse.wf`-sourced game art; `assets/nav/NOTICE.md` records the provenance of each file.

## Considered Options

- **Fetch the same art at runtime through the icon cache (`OFFICIAL_WARFRAME_UI_ICONS` + `game_icon`)**, like the rest of the app. This was the previous approach. We dropped it because the upstream URL of each WFHelper icon is unknown, the wiki/`browse.wf` substitutes do not match WFHelper's look, and the Sidebar showed Lucide fallbacks until the first download finished.
- **Draw original WarMon icons.** This avoids third-party art entirely but defeats the goal of visual parity with WFHelper.

## Consequences

- The Sidebar is an explicit exception to the style guide's "fetch official icons at runtime" rule, and to SPEC Principle 5's permissive-licence wording, which covers WarMon's own code and assets, not credited Warframe fan art.
- If Digital Extremes ever asks for the art to be removed: delete `crates/warmon-ui/assets/nav/`, empty the `NAV_ICONS` list in `assets.rs` (its `include_bytes!` would otherwise fail the build), point the `nav_look` entries at `NavIcon::Game`/`NavIcon::Lucide` (adding `OFFICIAL_WARFRAME_UI_ICONS` keys as needed), and drop the two bundled-icon tests in `nav.rs`. Nothing outside `warmon-ui` changes.
