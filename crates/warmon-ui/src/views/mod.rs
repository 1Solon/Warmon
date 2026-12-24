//! All 16 WarMon GPUI views (`M1`–`M5`) + shared interactive view filter/sort state.

pub mod dailies;
pub mod dashboard;
pub mod foundry;
pub mod inventory;
pub mod market;
pub mod market_analysis;
pub mod mastery;
pub mod missions;
pub mod relics;
pub mod rivens;
pub mod settings;
pub mod setup;
pub mod stats;
pub mod syndicates;
pub mod wiki;
pub mod world;

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{ScrollHandle, UniformListScrollHandle};
use warmon_domain::{
    ChecklistUserPeriod, FoundryStatus, InternalPath, MasteryCategory, MasteryProjection,
    RelicPlannerRow, RelicQuality,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InventoryCategoryTab {
    #[default]
    AllParts,
    Relics,
    Mods,
    Arcanes,
    Misc,
    Sets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InventorySortCol {
    #[default]
    Amount,
    Name,
    Platinum,
    Ducats,
}

impl InventorySortCol {
    pub const ALL: [Self; 4] = [Self::Amount, Self::Platinum, Self::Ducats, Self::Name];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Amount => "Amount",
            Self::Name => "Name",
            Self::Platinum => "Platinum",
            Self::Ducats => "Ducats",
        }
    }
}

#[derive(Debug, Clone)]
pub struct InventoryViewState {
    pub active_tab: InventoryCategoryTab,
    pub search_query: String,
    pub filters_open: bool,
    pub sort_menu_open: bool,
    pub vaulted_only: bool,
    pub unvaulted_only: bool,
    pub tradable_only: bool,
    pub blueprints_only: bool,
    pub prime_only: bool,
    pub sort_col: InventorySortCol,
    pub sort_desc: bool,
    pub scroll_handle: UniformListScrollHandle,
}

impl Default for InventoryViewState {
    fn default() -> Self {
        Self {
            active_tab: InventoryCategoryTab::AllParts,
            search_query: String::new(),
            filters_open: false,
            sort_menu_open: false,
            vaulted_only: false,
            unvaulted_only: false,
            tradable_only: false,
            blueprints_only: false,
            prime_only: false,
            sort_col: InventorySortCol::Amount,
            sort_desc: true,
            scroll_handle: UniformListScrollHandle::new(),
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
    pub dailies_search_query: String,
    pub dailies_editing: bool,
    pub dailies_expanded: HashSet<String>,
    pub dailies_draft_label: String,
    pub dailies_draft_period: ChecklistUserPeriod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoundryCategory {
    All,
    #[default]
    Warframe,
    Primary,
    Secondary,
    Melee,
    Modular,
    Arch,
    Companion,
}

#[derive(Debug, Clone)]
pub struct FoundryComponentSlot {
    pub internal_path: InternalPath,
    pub art_path: String,
    pub needed: i64,
    pub owned: i64,
    pub bp_owned: i64,
    pub has_owned_relic: bool,
    pub crafting_completion_ms: Option<i64>,
    pub is_main_bp: bool,
}

#[derive(Debug, Clone)]
pub struct AlecaFoundryEntry {
    pub internal_path: InternalPath,
    pub recipe_path: Option<InternalPath>,
    pub name: String,
    pub category: FoundryCategory,
    pub mastered: bool,
    pub owned: bool,
    pub vaulted: bool,
    pub resurgence: bool,
    pub helminth_subsumed: bool,
    pub forma_count: i32,
    pub status: FoundryStatus,
    pub crafting_completion_ms: Option<i64>,
    pub components: Vec<FoundryComponentSlot>,
}

#[derive(Debug, Clone, Default)]
pub struct FoundryCache {
    pub key: (usize, usize, usize, usize, usize),
    pub ready_bp_count: usize,
    pub entries: Vec<AlecaFoundryEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct FoundryViewState {
    pub category: FoundryCategory,
    pub search_query: String,
    pub filters_open: bool,
    pub ready_only: bool,
    pub crafting_only: bool,
    pub hide_mastered: bool,
    pub owned_only: bool,
    pub hide_owned: bool,
    pub favorites_only: bool,
    pub hide_vaulted: bool,
    pub favorites: HashSet<String>,
    pub scroll_handle: UniformListScrollHandle,
    pub cache: FoundryCache,
}

impl FoundryViewState {
    pub fn initial() -> Self {
        Self {
            category: FoundryCategory::Warframe,
            search_query: String::new(),
            filters_open: false,
            ready_only: false,
            crafting_only: false,
            hide_mastered: false,
            owned_only: false,
            hide_owned: false,
            favorites_only: false,
            hide_vaulted: false,
            favorites: HashSet::new(),
            scroll_handle: UniformListScrollHandle::new(),
            cache: FoundryCache::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollectionCategoryTab {
    #[default]
    All,
    Category(MasteryCategory),
    IncompleteSets,
}

#[derive(Debug, Clone, Default)]
pub struct MasteryCache {
    /// `(inv_ptr, items_ptr, recipes_ptr, relics_ptr, prices_ptr, circuit_hash, ready_pending_count, hide_founder, squad_size)`
    pub key: (usize, usize, usize, usize, usize, u64, usize, bool, usize),
    pub projection: Arc<MasteryProjection>,
}

#[derive(Debug, Clone)]
pub struct MasteryViewState {
    pub prefs_hydrated: bool,
    /// `0` = Roadmap (default), `1` = Collection, `2` = Planned, `3` = Codex, `4` = Incarnon.
    pub active_tab: usize,
    /// `0` = Easy, `1` = From Relics, `2` = With Platinum.
    pub roadmap_mode: usize,
    /// `0` = Recommended, `1` = Most XP, `2` = Lowest Price.
    pub roadmap_sort: usize,
    pub roadmap_category: Option<MasteryCategory>,
    /// `1..=4` squad size for From Relics DP probability.
    pub squad_size: usize,
    pub hide_mr_locked: bool,
    pub breakdown_expanded: bool,
    pub archon_expanded: bool,
    pub collection_category: CollectionCategoryTab,
    /// `0` = All, `1` = Missing, `2` = In Progress, `3` = Mastered.
    pub collection_status: usize,
    /// `0` = Name, `1` = Mastery XP, `2` = Owned, `3` = Parts Owned, `4` = Platinum.
    pub collection_sort: usize,
    /// `None` = Any, `Some(true)` = Vaulted, `Some(false)` = Active.
    pub filter_vaulted: Option<bool>,
    /// `None` = Any, `Some(true)` = Prime only, `Some(false)` = Non-Prime only.
    pub filter_prime: Option<bool>,
    /// `None` = Any, `Some(true)` = Subsumed, `Some(false)` = Needs Helminth.
    pub filter_helminth: Option<bool>,
    /// `None` = Any, `Some(0)` = Ready, `Some(1)` = Crafting, `Some(2)` = Claimable.
    pub filter_foundry: Option<usize>,
    /// `0` = All, `1` = Unlocked, `2` = Adapter Owned, `3` = Missing.
    pub incarnon_filter: usize,
    pub filters_open: bool,
    pub sort_menu_open: bool,
    pub details_open: bool,
    pub search_query: String,
    pub scroll_handle: UniformListScrollHandle,
    pub panel_scroll_handle: ScrollHandle,
    pub cache: MasteryCache,
}

impl Default for MasteryViewState {
    fn default() -> Self {
        Self::initial()
    }
}

impl MasteryViewState {
    pub fn initial() -> Self {
        Self {
            prefs_hydrated: false,
            active_tab: 0,
            roadmap_mode: 0,
            roadmap_sort: 0,
            roadmap_category: None,
            squad_size: 1,
            hide_mr_locked: false,
            breakdown_expanded: true,
            archon_expanded: false,
            collection_category: CollectionCategoryTab::All,
            collection_status: 0,
            collection_sort: 0,
            filter_vaulted: None,
            filter_prime: None,
            filter_helminth: None,
            filter_foundry: None,
            incarnon_filter: 0,
            filters_open: false,
            sort_menu_open: false,
            details_open: false,
            search_query: String::new(),
            scroll_handle: UniformListScrollHandle::new(),
            panel_scroll_handle: ScrollHandle::new(),
            cache: MasteryCache::default(),
        }
    }

    pub fn to_prefs(&self) -> warmon_domain::MasteryUiPrefs {
        warmon_domain::MasteryUiPrefs {
            active_tab: self.active_tab,
            roadmap_mode: self.roadmap_mode,
            squad_size: self.squad_size.clamp(1, 4),
            breakdown_expanded: self.breakdown_expanded,
            archon_expanded: self.archon_expanded,
            hide_mr_locked: self.hide_mr_locked,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RelicsCache {
    pub key: (usize, usize, RelicQuality, u8),
    pub total_owned_relics: i64,
    pub owned_types: usize,
    pub rows: Vec<RelicPlannerRow>,
}

impl Default for RelicsCache {
    fn default() -> Self {
        Self {
            key: (0, 0, RelicQuality::Intact, 0),
            total_owned_relics: 0,
            owned_types: 0,
            rows: Vec::new(),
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
    pub scroll_handle: UniformListScrollHandle,
    pub cache: RelicsCache,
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
            scroll_handle: UniformListScrollHandle::new(),
            cache: RelicsCache::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RivensViewState {
    /// `0` = Unveiled, `1` = Veiled, `2` = Riven Finder.
    pub active_tab: usize,
    pub search_query: String,
    pub scroll_handle: UniformListScrollHandle,
}

impl Default for RivensViewState {
    fn default() -> Self {
        Self {
            active_tab: 0,
            search_query: String::new(),
            scroll_handle: UniformListScrollHandle::new(),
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
    pub market_browse_scroll: UniformListScrollHandle,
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
            market_browse_scroll: UniformListScrollHandle::new(),
        }
    }
}
