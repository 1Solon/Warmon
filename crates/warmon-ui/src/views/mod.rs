//! All 17 WarMon GPUI views (`M1`–`M5`) + shared interactive view filter/sort state.

pub mod dashboard;
pub mod foundry;
pub mod inventory;
pub mod market;
pub mod market_analysis;
pub mod mastery;
pub mod missions;
pub mod relics;
pub mod rivens;
pub mod run_analysis;
pub mod settings;
pub mod setup;
pub mod stats;
pub mod syndicates;
pub mod wiki;
pub mod world;

use warmon_domain::RelicQuality;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InventorySortCol {
    #[default]
    Name,
    Category,
    Quantity,
    Ducats,
    Sellable,
}

#[derive(Debug, Clone)]
pub struct InventoryViewState {
    pub active_tab: usize,
    pub search_query: String,
    pub grid_mode: bool,
    pub safe_to_sell_only: bool,
    pub vaulted_only: bool,
    pub tradable_only: bool,
    pub sort_col: InventorySortCol,
    pub sort_desc: bool,
    pub visible_limit: usize,
}

impl Default for InventoryViewState {
    fn default() -> Self {
        Self {
            active_tab: 0,
            search_query: String::new(),
            grid_mode: true,
            safe_to_sell_only: false,
            vaulted_only: false,
            tradable_only: false,
            sort_col: InventorySortCol::Quantity,
            sort_desc: true,
            visible_limit: 120,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WorldViewState {
    /// `None` = All eras, or `"Lith"`, `"Meso"`, `"Neo"`, `"Axi"`, `"Requiem"`, `"Omnia"`.
    pub fissure_era: Option<&'static str>,
    /// `0` = All, `1` = Normal, `2` = Steel Path.
    pub fissure_mode: u8,
    pub arbi_favorites_only: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FoundryViewState {
    pub search_query: String,
    pub grid_mode: bool,
    pub ready_only: bool,
    pub visible_limit: usize,
}

impl FoundryViewState {
    pub fn initial() -> Self {
        Self {
            search_query: String::new(),
            grid_mode: true,
            ready_only: false,
            visible_limit: 96,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MasteryViewState {
    /// `0` = Collection, `1` = Roadmap, `2` = Planned, `3` = Codex, `4` = Incarnon.
    pub active_tab: usize,
    pub grid_mode: bool,
    pub category_filter: Option<&'static str>,
    pub unmastered_only: bool,
    pub search_query: String,
    pub visible_limit: usize,
}

impl MasteryViewState {
    pub fn initial() -> Self {
        Self {
            active_tab: 0,
            grid_mode: true,
            category_filter: None,
            unmastered_only: false,
            search_query: String::new(),
            visible_limit: 120,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RelicsViewState {
    pub era_filter: Option<&'static str>,
    pub grid_mode: bool,
    pub owned_only: bool,
    pub hide_vaulted: bool,
    pub quality: RelicQuality,
    pub squad_size: u8,
    pub search_query: String,
    pub visible_limit: usize,
}

impl Default for RelicsViewState {
    fn default() -> Self {
        Self {
            era_filter: None,
            grid_mode: true,
            owned_only: true,
            hide_vaulted: false,
            quality: RelicQuality::Radiant,
            squad_size: 4,
            search_query: String::new(),
            visible_limit: 96,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RivensViewState {
    /// `0` = Unveiled, `1` = Veiled, `2` = Riven Finder.
    pub active_tab: usize,
    pub search_query: String,
    pub visible_limit: usize,
}

impl Default for RivensViewState {
    fn default() -> Self {
        Self {
            active_tab: 0,
            search_query: String::new(),
            visible_limit: 60,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ViewStates {
    pub inventory: InventoryViewState,
    pub world: WorldViewState,
    pub foundry: FoundryViewState,
    pub mastery: MasteryViewState,
    pub relics: RelicsViewState,
    pub rivens: RivensViewState,
    /// `"7D"`, `"30D"`, `"90D"`, `"YoY"`, `"All"`.
    pub market_analysis_range: &'static str,
    pub market_search: String,
}

impl Default for ViewStates {
    fn default() -> Self {
        Self {
            inventory: InventoryViewState::default(),
            world: WorldViewState::default(),
            foundry: FoundryViewState::initial(),
            mastery: MasteryViewState::initial(),
            relics: RelicsViewState::default(),
            rivens: RivensViewState::default(),
            market_analysis_range: "30D",
            market_search: String::new(),
        }
    }
}
