//! How each **Nav Entry** looks: its label and icon. One exhaustive table, so a new
//! [`NavEntry`] fails to compile until it is given both.

use gpui::{
    AnyElement, ImgResourceLoader, IntoElement, Resource, Styled, StyledImage as _, img, px,
};
use gpui_kit::assets::IconName;
use warmon_app::CatalogState;
use warmon_domain::NavEntry;

use crate::components::{game_icon, ui_icon};
use crate::i18n::MsgKey;
use crate::theme::HexColor;

/// Where a **Nav Entry**'s icon comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavIcon {
    /// WFHelper art compiled into the app (`assets/nav`, see its `NOTICE.md`).
    Bundled {
        asset_path: &'static str,
    },
    /// A cached official game icon, with a Lucide glyph until it is on disk.
    Game {
        key: &'static str,
        fallback: IconName,
    },
    Lucide(IconName),
}

#[derive(Debug, Clone, Copy)]
pub struct NavLook {
    pub label: MsgKey,
    pub icon: NavIcon,
}

pub fn nav_look(entry: NavEntry) -> NavLook {
    let (label, icon) = match entry {
        NavEntry::Dashboard => (
            MsgKey::NavDashboard,
            NavIcon::Lucide(IconName::LayoutDashboard),
        ),
        NavEntry::Inventory => (
            MsgKey::NavInventory,
            NavIcon::Bundled {
                asset_path: "nav/inventory.png",
            },
        ),
        NavEntry::Foundry => (
            MsgKey::NavFoundry,
            NavIcon::Bundled {
                asset_path: "nav/foundry.png",
            },
        ),
        NavEntry::Mastery => (
            MsgKey::NavMastery,
            NavIcon::Bundled {
                asset_path: "nav/mastery.png",
            },
        ),
        NavEntry::Stats => (
            MsgKey::NavStats,
            NavIcon::Bundled {
                asset_path: "nav/stats.png",
            },
        ),
        NavEntry::World => (
            MsgKey::NavWorld,
            NavIcon::Bundled {
                asset_path: "nav/world.png",
            },
        ),
        NavEntry::Syndicates => (
            MsgKey::NavSyndicates,
            NavIcon::Game {
                key: "nav_syndicates",
                fallback: IconName::Shield,
            },
        ),
        NavEntry::Market => (
            MsgKey::NavMarket,
            NavIcon::Bundled {
                asset_path: "nav/market.png",
            },
        ),
        NavEntry::MarketAnalysis => (
            MsgKey::NavMarketAnalysis,
            NavIcon::Bundled {
                asset_path: "nav/market_analysis.png",
            },
        ),
        NavEntry::Relics => (
            MsgKey::NavRelics,
            NavIcon::Bundled {
                asset_path: "nav/relics.png",
            },
        ),
        NavEntry::Wiki => (MsgKey::NavWiki, NavIcon::Lucide(IconName::BookOpen)),
        NavEntry::Rivens => (
            MsgKey::NavRivens,
            NavIcon::Bundled {
                asset_path: "nav/rivens.png",
            },
        ),
        NavEntry::RunAnalysis => (
            MsgKey::NavRunAnalysis,
            NavIcon::Bundled {
                asset_path: "nav/run_analysis.png",
            },
        ),
        NavEntry::Missions => (
            MsgKey::NavMissions,
            NavIcon::Game {
                key: "nav_missions",
                fallback: IconName::Crosshair,
            },
        ),
        NavEntry::Settings => (
            MsgKey::NavSettings,
            NavIcon::Bundled {
                asset_path: "nav/settings.png",
            },
        ),
    };
    NavLook { label, icon }
}

/// Render a **Nav Entry**'s icon. `color` tints the Lucide and fallback glyphs only; bundled
/// art is drawn as-is, like WFHelper.
pub fn nav_icon(
    catalog: &CatalogState,
    entry: NavEntry,
    size_px: f32,
    color: HexColor,
) -> AnyElement {
    match nav_look(entry).icon {
        NavIcon::Bundled { asset_path: path } => img(path)
            .flex_shrink_0()
            .size(px(size_px))
            .object_fit(gpui::ObjectFit::Contain)
            .into_any_element(),
        NavIcon::Game { key, fallback } => game_icon(catalog, key, fallback, size_px, color),
        NavIcon::Lucide(name) => ui_icon(name, size_px, color),
    }
}

/// Start decoding the bundled **Nav Entry** icons so the **Sidebar** paints them on its first
/// frame instead of a blank square.
pub fn predecode_nav_icons(cx: &mut gpui::App) {
    for entry in NavEntry::ALL {
        if let NavIcon::Bundled { asset_path: path } = nav_look(entry).icon {
            let _ = cx.fetch_asset::<ImgResourceLoader>(&Resource::Embedded(path.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use super::*;
    use crate::assets::WarMonAssets;

    #[test]
    fn every_bundled_nav_icon_loads_from_the_app_assets() {
        let mut bundled = 0;
        for entry in NavEntry::ALL {
            if let NavIcon::Bundled { asset_path: path } = nav_look(entry).icon {
                let bytes = WarMonAssets.load(path).expect("load").expect("present");
                assert!(bytes.len() > 100, "{entry:?} icon is empty");
                bundled += 1;
            }
        }
        assert_eq!(bundled, 11);
    }

    #[test]
    fn wfhelpers_hand_made_entries_keep_warmon_icons() {
        for entry in [
            NavEntry::Dashboard,
            NavEntry::Syndicates,
            NavEntry::Missions,
            NavEntry::Wiki,
        ] {
            assert!(
                !matches!(nav_look(entry).icon, NavIcon::Bundled { .. }),
                "{entry:?} should keep WarMon's icon"
            );
        }
    }

    /// GPUI shrinks images without smoothing, so a 512px icon drawn at 24px drops thin lines.
    /// Bundled icons are pre-scaled to 2x the **Sidebar** size with a transparent margin, so
    /// nothing at the artwork's edge is lost.
    #[test]
    fn bundled_nav_icons_are_prescaled_with_a_transparent_margin() {
        for entry in NavEntry::ALL {
            let NavIcon::Bundled { asset_path: path } = nav_look(entry).icon else {
                continue;
            };
            let bytes = WarMonAssets.load(path).expect("load").expect("present");
            let icon = image::load_from_memory(&bytes)
                .unwrap_or_else(|e| panic!("{entry:?} icon does not decode: {e}"))
                .to_rgba8();
            assert_eq!(icon.dimensions(), (48, 48), "{entry:?} icon size");
            let edge_opaque = icon
                .enumerate_pixels()
                .filter(|(x, y, _)| *x < 2 || *y < 2 || *x >= 46 || *y >= 46)
                .any(|(_, _, px)| px[3] != 0);
            assert!(!edge_opaque, "{entry:?} icon touches its edge");
        }
    }
}
