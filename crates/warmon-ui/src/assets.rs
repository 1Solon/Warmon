//! Embedded app assets layered over `gpui_kit`'s Lucide set: the **Sidebar** nav icons
//! (from WFHelper, see `assets/nav/NOTICE.md`) are compiled in so they paint on the first frame.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Embedded path of the bundled icon for a **Nav Entry**, if it has one.
pub fn nav_icon_path(id: &str) -> Option<&'static str> {
    NAV_ICONS
        .iter()
        .find(|(path, _)| path.trim_start_matches("nav/").split('.').next() == Some(id))
        .map(|(path, _)| *path)
}

const NAV_ICONS: &[(&str, &[u8])] = &[
    (
        "nav/inventory.png",
        include_bytes!("../assets/nav/inventory.png"),
    ),
    (
        "nav/foundry.png",
        include_bytes!("../assets/nav/foundry.png"),
    ),
    (
        "nav/mastery.png",
        include_bytes!("../assets/nav/mastery.png"),
    ),
    ("nav/stats.png", include_bytes!("../assets/nav/stats.png")),
    ("nav/world.png", include_bytes!("../assets/nav/world.png")),
    ("nav/market.png", include_bytes!("../assets/nav/market.png")),
    (
        "nav/market_analysis.png",
        include_bytes!("../assets/nav/market_analysis.png"),
    ),
    ("nav/relics.png", include_bytes!("../assets/nav/relics.png")),
    ("nav/rivens.png", include_bytes!("../assets/nav/rivens.png")),
    (
        "nav/run_analysis.webp",
        include_bytes!("../assets/nav/run_analysis.webp"),
    ),
    (
        "nav/settings.png",
        include_bytes!("../assets/nav/settings.png"),
    ),
];

/// WarMon's asset source: bundled nav icons first, then `gpui_kit`'s icons.
pub struct WarMonAssets;

impl AssetSource for WarMonAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = NAV_ICONS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out = gpui_kit::assets::AllAssets.list(path)?;
        out.extend(
            NAV_ICONS
                .iter()
                .filter(|(p, _)| p.starts_with(path))
                .map(|(p, _)| SharedString::from(*p)),
        );
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_wfhelper_nav_entry_has_a_bundled_icon_that_loads() {
        for id in [
            "inventory",
            "foundry",
            "mastery",
            "stats",
            "world",
            "market",
            "market_analysis",
            "relics",
            "rivens",
            "run_analysis",
            "settings",
        ] {
            let path = nav_icon_path(id).unwrap_or_else(|| panic!("no icon for {id}"));
            let bytes = WarMonAssets.load(path).expect("load").expect("present");
            assert!(bytes.len() > 100, "{id} icon is empty");
        }
    }

    #[test]
    fn hand_made_entries_keep_warmon_icons() {
        for id in ["dashboard", "syndicates", "missions", "wiki"] {
            assert_eq!(nav_icon_path(id), None, "{id} should not be bundled");
        }
    }

    #[test]
    fn lucide_icons_still_load_through_the_layered_source() {
        let path = gpui_kit::assets::IconName::Settings.path();
        assert!(WarMonAssets.load(&path).expect("load").is_some());
    }
}
