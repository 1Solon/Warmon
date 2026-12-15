//! Embedded app assets layered over `gpui_kit`'s Lucide set: the **Sidebar** nav icons
//! (from WFHelper, see `assets/nav/NOTICE.md`) are compiled in so they paint on the first frame.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// `("nav/<file>", bytes)`, written once per file.
macro_rules! nav_asset {
    ($file:literal) => {
        (
            concat!("nav/", $file),
            include_bytes!(concat!("../assets/nav/", $file)).as_slice(),
        )
    };
}

const NAV_ICONS: &[(&str, &[u8])] = &[
    nav_asset!("dashboard.png"),
    nav_asset!("inventory.png"),
    nav_asset!("foundry.png"),
    nav_asset!("mastery.png"),
    nav_asset!("stats.png"),
    nav_asset!("world.png"),
    nav_asset!("market.png"),
    nav_asset!("market_analysis.png"),
    nav_asset!("relics.png"),
    nav_asset!("wiki.png"),
    nav_asset!("rivens.png"),
    nav_asset!("run_analysis.png"),
    nav_asset!("settings.png"),
    nav_asset!("lotus_crest.svg"),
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
    fn lucide_icons_still_load_through_the_layered_source() {
        for icon in [
            gpui_kit::assets::IconName::Settings,
            gpui_kit::assets::IconName::WindowMinimize,
            gpui_kit::assets::IconName::WindowMaximize,
            gpui_kit::assets::IconName::WindowRestore,
            gpui_kit::assets::IconName::WindowClose,
        ] {
            let path = icon.path();
            let bytes = WarMonAssets
                .load(&path)
                .expect("load")
                .expect("icon asset must exist");
            assert!(!bytes.is_empty(), "icon {path} must be non-empty");
        }
        let crest = WarMonAssets
            .load("nav/lotus_crest.svg")
            .expect("load crest")
            .expect("lotus_crest.svg must exist");
        assert!(!crest.is_empty());
    }
}
