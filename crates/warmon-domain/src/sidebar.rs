//! The **Sidebar**: which **Nav Entries** exist, and how wide it is.

/// One row of the **Sidebar** that opens a top-level view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavEntry {
    Dashboard,
    Inventory,
    Foundry,
    Mastery,
    Stats,
    World,
    Syndicates,
    Market,
    MarketAnalysis,
    Relics,
    Wiki,
    Rivens,
    RunAnalysis,
    Missions,
    Settings,
}

impl NavEntry {
    /// Every **Nav Entry**, listable ones first in default order, then Settings.
    pub const ALL: [Self; 15] = [
        Self::Dashboard,
        Self::Inventory,
        Self::Foundry,
        Self::Mastery,
        Self::Stats,
        Self::World,
        Self::Syndicates,
        Self::Market,
        Self::MarketAnalysis,
        Self::Relics,
        Self::Wiki,
        Self::Rivens,
        Self::RunAnalysis,
        Self::Missions,
        Self::Settings,
    ];

    /// The id saved in `workspaces.toml` (`sidebar_order`, `hidden_routes`).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Inventory => "inventory",
            Self::Foundry => "foundry",
            Self::Mastery => "mastery",
            Self::Stats => "stats",
            Self::World => "world",
            Self::Syndicates => "syndicates",
            Self::Market => "market",
            Self::MarketAnalysis => "market_analysis",
            Self::Relics => "relics",
            Self::Wiki => "wiki",
            Self::Rivens => "rivens",
            Self::RunAnalysis => "run_analysis",
            Self::Missions => "missions",
            Self::Settings => "settings",
        }
    }

    /// Whether the entry sits in the scrolling list; Settings is pinned below it instead.
    pub fn is_listed(self) -> bool {
        self != Self::Settings
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|entry| entry.id() == id)
    }
}

/// Width in px of the **Rail**.
pub const SIDEBAR_RAIL_WIDTH: u16 = 64;
/// A drag that leaves the **Sidebar** narrower than this collapses it to the **Rail**.
pub const SIDEBAR_SNAP_TO_RAIL_BELOW: f32 = 120.0;
/// Narrowest expanded **Sidebar** width in px.
pub const SIDEBAR_WIDTH_MIN: u16 = 160;
/// Widest expanded **Sidebar** width in px.
pub const SIDEBAR_WIDTH_MAX: u16 = 400;
/// Expanded **Sidebar** width in px for a fresh **Workspace**, and after a reset.
pub const SIDEBAR_WIDTH_DEFAULT: u16 = 300;

/// How the **Sidebar** is shown: as the **Rail**, or expanded to a width in px.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarSize {
    Rail,
    Expanded(u16),
}

impl SidebarSize {
    /// Rendered width in px.
    pub fn width_px(self) -> f32 {
        match self {
            Self::Rail => f32::from(SIDEBAR_RAIL_WIDTH),
            Self::Expanded(width) => f32::from(width),
        }
    }

    pub fn is_rail(self) -> bool {
        self == Self::Rail
    }
}

/// What a **Workspace** remembers about its **Sidebar**. `width` is the last expanded width,
/// kept while collapsed to the **Rail** so expanding restores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidebarState {
    pub collapsed: bool,
    pub width: u16,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            collapsed: false,
            width: SIDEBAR_WIDTH_DEFAULT,
        }
    }
}

impl SidebarState {
    /// A state with `width` clamped to the expanded range, e.g. after reading a hand-edited file.
    pub fn new(collapsed: bool, width: u16) -> Self {
        Self {
            collapsed,
            width: clamp_width(f32::from(width)),
        }
    }

    pub fn size(self) -> SidebarSize {
        if self.collapsed {
            SidebarSize::Rail
        } else {
            SidebarSize::Expanded(clamp_width(f32::from(self.width)))
        }
    }

    /// The state after a resize drag released with the **Sidebar** `width_px` wide.
    pub fn dragged_to(self, width_px: f32) -> Self {
        if width_px < SIDEBAR_SNAP_TO_RAIL_BELOW {
            return Self {
                collapsed: true,
                ..self
            };
        }
        Self {
            collapsed: false,
            width: clamp_width(width_px),
        }
    }

    /// Collapse to the **Rail**, or expand back to the last expanded width.
    pub fn toggled(self) -> Self {
        Self {
            collapsed: !self.collapsed,
            ..self
        }
    }
}

fn clamp_width(width_px: f32) -> u16 {
    width_px.clamp(f32::from(SIDEBAR_WIDTH_MIN), f32::from(SIDEBAR_WIDTH_MAX)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_nav_entry_round_trips_through_its_saved_id() {
        for entry in NavEntry::ALL {
            assert_eq!(NavEntry::from_id(entry.id()), Some(entry));
        }
        assert_eq!(
            NavEntry::from_id("market_analysis"),
            Some(NavEntry::MarketAnalysis)
        );
        assert_eq!(NavEntry::from_id("bogus"), None);
    }

    #[test]
    fn a_fresh_sidebar_is_expanded_at_the_default_width() {
        assert_eq!(SidebarState::default().size(), SidebarSize::Expanded(300));
    }

    #[test]
    fn dragging_narrower_than_the_snap_point_collapses_to_the_rail_and_keeps_the_width() {
        let state = SidebarState::default().dragged_to(119.0);
        assert_eq!(state.size(), SidebarSize::Rail);
        assert_eq!(state.toggled().size(), SidebarSize::Expanded(300));
    }

    #[test]
    fn dragged_width_stays_between_160_and_400_px() {
        let start = SidebarState::default();
        assert_eq!(start.dragged_to(120.0).size(), SidebarSize::Expanded(160));
        assert_eq!(start.dragged_to(250.4).size(), SidebarSize::Expanded(250));
        assert_eq!(start.dragged_to(900.0).size(), SidebarSize::Expanded(400));
    }

    #[test]
    fn collapse_toggle_flips_between_rail_and_the_last_expanded_width() {
        let narrow = SidebarState::default().dragged_to(200.0);
        assert_eq!(narrow.toggled().size(), SidebarSize::Rail);
        assert_eq!(
            narrow.toggled().toggled().size(),
            SidebarSize::Expanded(200)
        );
    }

    #[test]
    fn hand_edited_out_of_range_width_is_clamped() {
        let too_wide = SidebarState {
            collapsed: false,
            width: 5000,
        };
        let too_narrow = SidebarState {
            collapsed: false,
            width: 10,
        };
        assert_eq!(too_wide.size(), SidebarSize::Expanded(400));
        assert_eq!(too_narrow.size(), SidebarSize::Expanded(160));
    }
}
