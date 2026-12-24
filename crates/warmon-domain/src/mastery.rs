//! Pure WarMon Mastery domain model, parsers, static reference tables, and projection engine.
//!
//! Zero IO, zero async, zero OS, zero GPU (`ADR-0001`).
//! Covers:
//! - Exact Warframe Mastery XP math (Rank 0..30, Legendary 1..N, Rank-40 **Partially Mastered**,
//!   **Ungilded** modulars, 6k vs. 3k XP classes, Founder exclusion)
//! - **Personal Profile** (`getProfileViewingData.php`) & `inventory.json` extras parsing
//!   (Star Chart, Steel Path, Junctions, Railjack/Duviri Intrinsics, Helminth, Archon Shards,
//!   Codex scans, Incarnon evolutions & spare Genesis adapters)
//! - **Mastery Roadmap** (8-tier Easy ladder + missing Intrinsics, exact 1–4p Relic DP odds,
//!   strict missing-part Platinum cost with unpriced hydration list)
//! - **Collection** + **Incomplete Sets**
//! - **Mastery Plan** (`Planned` pinned queue with shared-pool combined material rollups &
//!   auto-unpin detection)
//! - **Codex** & **Incarnon** projections

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CatalogItem, CatalogRecipe, CatalogRelic, DomainError, FoundryStatus, InternalPath,
    InventoryHolding, MasteryRoadmapTier, MasteryXpRecord, OwnedRelicSpec, PendingRecipe,
    RelicDropOutcome, RelicRefinement, compute_relic_completion_prob_dp,
    evaluate_foundry_buildability,
};

// ============================================================================
// Core Mastery Types & Preferences
// ============================================================================

/// Canonical mastery state of a masterable **Catalog Item**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MasteryStatus {
    Mastered,
    PartiallyMastered,
    Ungilded,
    InProgress,
    Missing,
}

impl MasteryStatus {
    pub fn is_in_progress_bucket(self) -> bool {
        matches!(
            self,
            Self::InProgress | Self::PartiallyMastered | Self::Ungilded
        )
    }
}

/// Canonical 9 equipment categories shown in **Mastery** breakdowns and Collection filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MasteryCategory {
    Warframes,
    Primary,
    Secondary,
    Melee,
    Companions,
    Archwing,
    Amps,
    Necramech,
    Misc,
}

impl MasteryCategory {
    pub const ALL: [Self; 9] = [
        Self::Warframes,
        Self::Primary,
        Self::Secondary,
        Self::Melee,
        Self::Companions,
        Self::Archwing,
        Self::Amps,
        Self::Necramech,
        Self::Misc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Warframes => "Warframes",
            Self::Primary => "Primary",
            Self::Secondary => "Secondary",
            Self::Melee => "Melee",
            Self::Companions => "Companions",
            Self::Archwing => "Archwing",
            Self::Amps => "Amps",
            Self::Necramech => "Necramech",
            Self::Misc => "Misc",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressPair {
    pub done: u32,
    pub total: u32,
}

impl ProgressPair {
    pub fn fraction(self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f32 / self.total as f32).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarChartProgress {
    pub normal: ProgressPair,
    pub junctions: ProgressPair,
    pub steel_path: ProgressPair,
    pub steel_path_junctions: ProgressPair,
}

impl StarChartProgress {
    pub fn has_any(&self) -> bool {
        self.normal.total > 0 || self.steel_path.total > 0 || self.junctions.total > 0
    }

    pub fn overall_fraction(&self) -> f32 {
        let done = self.normal.done
            + self.junctions.done
            + self.steel_path.done
            + self.steel_path_junctions.done;
        let total = self.normal.total
            + self.junctions.total
            + self.steel_path.total
            + self.steel_path_junctions.total;
        if total == 0 {
            0.0
        } else {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntrinsicsProgress {
    pub railjack: ProgressPair,
    pub drifter: ProgressPair,
}

impl IntrinsicsProgress {
    pub fn has_any(&self) -> bool {
        self.railjack.total > 0 || self.drifter.total > 0
    }

    pub fn overall_fraction(&self) -> f32 {
        let done = self.railjack.done + self.drifter.done;
        let total = self.railjack.total + self.drifter.total;
        if total == 0 {
            0.0
        } else {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        }
    }

    pub fn mastery_xp(&self) -> i64 {
        i64::from(self.railjack.done + self.drifter.done) * 1_500
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexScanEntry {
    pub internal_path: String,
    pub scans: u32,
}

/// Parsed **Personal Profile** snapshot from DE `getProfileViewingData.php`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalProfileSummary {
    pub account_id: String,
    pub display_name: Option<String>,
    pub mastery_rank: Option<i32>,
    pub star_chart: StarChartProgress,
    pub intrinsics: IntrinsicsProgress,
    pub codex_scans: Vec<CodexScanEntry>,
    pub synced_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchonShardColor {
    Crimson,
    Amber,
    Azure,
    Emerald,
    Topaz,
    Violet,
}

impl ArchonShardColor {
    pub const ALL: [Self; 6] = [
        Self::Crimson,
        Self::Amber,
        Self::Azure,
        Self::Emerald,
        Self::Topaz,
        Self::Violet,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crimson => "Crimson",
            Self::Amber => "Amber",
            Self::Azure => "Azure",
            Self::Emerald => "Emerald",
            Self::Topaz => "Topaz",
            Self::Violet => "Violet",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchonShardSlot {
    pub color: Option<ArchonShardColor>,
    pub tauforged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchonShardStock {
    pub color: ArchonShardColor,
    pub tauforged: bool,
    pub installed: u32,
    pub unsocketed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchonShardSummary {
    pub stock: Vec<ArchonShardStock>,
    pub installed_total: u32,
    pub unsocketed_total: u32,
    pub suits_with_shards: u32,
    pub by_suit: BTreeMap<String, Vec<ArchonShardSlot>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncarnonInventoryState {
    /// Weapon internal_path -> unlocked evolution tier (`1..=5`).
    pub evolutions: BTreeMap<String, u8>,
    /// Adapter internal_path -> spare count in MiscItems.
    pub spare_adapters: BTreeMap<String, i64>,
}

/// Persisted UI preferences for the Mastery view (`user_pins`, `kind = 'mastery_ui_prefs'`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasteryUiPrefs {
    /// `0` = Roadmap (default), `1` = Collection, `2` = Planned, `3` = Codex, `4` = Incarnon.
    #[serde(default)]
    pub active_tab: usize,
    /// `0` = Easy, `1` = From Relics, `2` = With Platinum.
    #[serde(default)]
    pub roadmap_mode: usize,
    /// `1..=4` squad size for From Relics DP calculation.
    #[serde(default = "default_squad_size")]
    pub squad_size: usize,
    /// Collapsible 3-card / 9-category breakdown expanded state.
    #[serde(default = "default_true")]
    pub breakdown_expanded: bool,
    /// Collapsible Archon Shards strip expanded state.
    #[serde(default)]
    pub archon_expanded: bool,
    /// Hide items whose `mastery_req > current_mr` in Roadmap.
    #[serde(default)]
    pub hide_mr_locked: bool,
}

fn default_squad_size() -> usize {
    1
}

fn default_true() -> bool {
    true
}

impl Default for MasteryUiPrefs {
    fn default() -> Self {
        Self {
            active_tab: 0,
            roadmap_mode: 0,
            squad_size: 1,
            breakdown_expanded: true,
            archon_expanded: false,
            hide_mr_locked: false,
        }
    }
}

// ============================================================================
// Exact Warframe Mastery Math
// ============================================================================

/// Cumulative Mastery XP required to reach `rank` (MR 0..30 = `2500 * r^2`, Legendary = `+147,500`/rank).
pub fn mastery_xp_for_rank(rank: i32) -> i64 {
    let r = i64::from(rank.max(0));
    if r <= 30 {
        2_500 * r * r
    } else {
        2_250_000 + 147_500 * (r - 30)
    }
}

/// Convert total Mastery XP into `(rank, xp_into_rank, xp_for_next)`.
pub fn mastery_rank_from_xp(total_xp: i64) -> (i32, i64, i64) {
    let xp = total_xp.max(0);
    let rank = if xp < 2_250_000 {
        ((xp as f64 / 2_500.0).sqrt().floor() as i32).clamp(0, 30)
    } else {
        30 + ((xp - 2_250_000) / 147_500) as i32
    };
    let floor_xp = mastery_xp_for_rank(rank);
    let next_xp = mastery_xp_for_rank(rank + 1);
    (rank, (xp - floor_xp).max(0), (next_xp - floor_xp).max(1))
}

/// Format MR rank label (`MR 14`, `LR 4`).
pub fn format_mastery_rank_label(rank: i32) -> String {
    if rank > 30 {
        format!("LR {}", rank - 30)
    } else {
        format!("MR {}", rank.max(0))
    }
}

/// Whether `item` is a 6,000-XP-at-Rank-30 class (200 MR XP / rank, 900k affinity for R30).
pub fn is_6k_mastery_item(path: &str, cat: MasteryCategory) -> bool {
    let low = path.to_ascii_lowercase();
    // Companion *weapons* (Sentinel weapons, MOA weapons, Hound melee weapons) yield 3,000 XP,
    // whereas Sentinels, Beasts, MOAs, and Hounds themselves yield 6,000 XP.
    let is_companion_weapon = low.contains("/sentinelweapons/")
        || low.contains("/moapetcomponents/")
        || low.contains("zanukapetmeleeweapon");
    if is_companion_weapon {
        return false;
    }
    matches!(
        cat,
        MasteryCategory::Warframes | MasteryCategory::Companions | MasteryCategory::Necramech
    ) || low.contains("/powersuits/archwing/")
        || low.contains("/spacesuits/")
        || low.contains("/hoverboard/")
        || low.contains("/crewshipharnesses/")
}

/// Whether `item` is a Rank-40 overleveling item (Kuva, Tenet, Coda, Necramechs, Paracesis).
pub fn is_rank_40_item(path: &str, name: &str, max_rank: Option<i32>) -> bool {
    if max_rank.is_some_and(|m| m >= 40) {
        return true;
    }
    let low_name = name.to_ascii_lowercase();
    let low_path = path.to_ascii_lowercase();
    low_name.starts_with("kuva ")
        || low_name.starts_with("tenet ")
        || low_name.starts_with("coda ")
        || low_name == "paracesis"
        || low_path.contains("/entratimech/")
        || low_path.contains("/nemesis/")
        || low_path.contains("/kuvalich/")
        || low_path.contains("/infestedlich/")
}

/// Whether `item` is a modular item that yields 0 Mastery XP until gilded and re-leveled.
pub fn is_modular_gildable(path: &str, name: &str) -> bool {
    let low_path = path.to_ascii_lowercase();
    let low_name = name.to_ascii_lowercase();
    if low_name == "mote amp" || low_name == "mote prism" || low_name == "sirocco" {
        return false;
    }
    low_path.contains("/operatoramplifiers/")
        || low_path.contains("/modularmelee")
        || low_path.contains("/ostron/melee/")
        || low_path.contains("/solarisunited/secondary/")
        || low_path.contains("/solarisunited/primary/")
        || low_path.contains("/hoverboard/")
        || low_path.contains("/moapets/")
        || low_path.contains("/zanukapets/")
        || low_path.contains("/infestedpredator/")
}

/// Founder-exclusive items hidden by default unless owned or `hide_founder == false`.
pub fn is_founder_item(name: &str) -> bool {
    matches!(name, "Excalibur Prime" | "Lato Prime" | "Skana Prime")
}

/// Only base Warframes (not Prime, Umbra, or Dex) can be subsumed to the Helminth.
pub fn is_subsumable_warframe(name: &str, cat: MasteryCategory) -> bool {
    if cat != MasteryCategory::Warframes {
        return false;
    }
    let low = name.trim().to_ascii_lowercase();
    !low.ends_with(" prime") && !low.ends_with(" umbra") && !low.ends_with(" dex")
}

/// Normalize a Warframe name to its Helminth family key (`"Nyx Prime"` -> `"nyx"`).
pub fn warframe_family_key(name: &str) -> String {
    let mut s = name.trim().to_ascii_lowercase();
    for suffix in [" blueprint", " chassis", " systems", " neuroptics"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_owned();
        }
    }
    for suffix in [" prime", " umbra", " dex"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_owned();
        }
    }
    s
}

/// Compute equipment rank (`0..=max_rank`) from accumulated Warframe affinity.
pub fn equipment_rank_from_affinity(xp: i64, is_6k: bool, max_rank: i32) -> i32 {
    if xp <= 0 {
        return 0;
    }
    let coeff = if is_6k { 1_000.0 } else { 500.0 };
    let rank = ((xp as f64) / coeff).sqrt().floor() as i32;
    rank.clamp(0, max_rank)
}

/// Classify a `CatalogItem` into one of the 9 canonical `MasteryCategory` buckets,
/// returning `None` for non-masterable items (recipes, resources, cosmetics, exalted weapons,
/// non-mastery modular sub-parts such as Zaw grips/links, Kitgun grips/loaders, Amp braces/scaffolds,
/// MOA/Hound non-head parts, Deimos antigens/mutagens, and K-Drive non-deck parts).
pub fn classify_mastery_category(item: &CatalogItem) -> Option<MasteryCategory> {
    // Reject non-equipment catalog categories up front so resources/cosmetics/mods/relics
    // (e.g., `/Lotus/Types/Game/KubrowPet/EggHatcher` = Incubator Power Core) never leak in.
    if !matches!(
        item.category.as_str(),
        "Warframe"
            | "Primary"
            | "Secondary"
            | "Melee"
            | "Weapon"
            | "Companion"
            | "Sentinel"
            | "Pet"
            | "Archwing"
            | "Archgun"
            | "Archmelee"
            | "Amp"
            | "Amps"
            | "Necramech"
            | "KDrive"
            | "Misc"
    ) {
        return None;
    }

    let p = item.internal_path.as_str();
    let low_p = p.to_ascii_lowercase();
    let low_n = item.name_en.trim().to_ascii_lowercase();

    if low_p.contains("/recipes/")
        || low_p.contains("/storeitems/")
        || low_p.contains("/cosmetics/")
        || low_p.contains("/decorations/")
        || low_p.contains("/exaltedweapons/")
        || low_p.contains("/specialitems/")
        || low_p.contains("/npc/")
        || low_p.contains("/test/")
        || low_p.contains("/developers/")
        || low_p.contains("/questversions/")
        || low_p.contains("/prototypeversions/")
        || low_p.contains("pvpvariant")
        || low_p.contains("doppelganger")
        || low_p.contains("/creaturepetparts/")
        || low_p.contains("/types/items/deimos/wounded")
        || low_n.ends_with(" blueprint")
        || low_n.ends_with(" component")
    {
        return None;
    }

    // Exalted Warframe / Necramech weapons (`category == "Weapon"` under Powersuits or NechroTech)
    // do not grant independent Mastery XP.
    if item.category == "Weapon"
        && (low_p.contains("/powersuits/") || low_p.contains("/nechrotech/"))
    {
        return None;
    }

    // Modular pet chassis power suits are never separately masterable.
    if low_p.contains("/moapets/moapetpowersuit")
        || (low_p.contains("/zanukapets/zanukapet") && low_p.ends_with("powersuit"))
    {
        return None;
    }

    // Modular MOA parts: only Heads (`MoaPetHead*`) grant mastery.
    if low_p.contains("/moapetparts/") {
        return if low_p.contains("moapethead") {
            Some(MasteryCategory::Companions)
        } else {
            None
        };
    }

    // Modular Hound parts: only Models (`ZanukaPetPartHead*`) grant mastery.
    if low_p.contains("/zanukapetparts/") {
        return if low_p.contains("zanukapetparthead") {
            Some(MasteryCategory::Companions)
        } else {
            None
        };
    }

    // Modular Zaw parts: only Strikes (`/tip/` or `/tips/`) grant mastery (and belong in Melee).
    if low_p.contains("/weapons/ostron/melee/") {
        return if low_p.contains("/tip/") || low_p.contains("/tips/") {
            Some(MasteryCategory::Melee)
        } else {
            None
        };
    }

    // Modular Kitgun parts (Solaris United & Deimos Infested): only Chambers (`/barrel/` or `/barrels/`) grant mastery.
    if low_p.contains("/weapons/solarisunited/") || low_p.contains("/infkitgun/") {
        return if low_p.contains("/barrel/") || low_p.contains("/barrels/") {
            Some(MasteryCategory::Secondary)
        } else {
            None
        };
    }

    // Operator Amps: only Prisms (or Mote Amp / Sirocco) grant mastery.
    if low_p.contains("/operatoramplifiers/") || low_p.contains("/operatoramps/") {
        if low_n.contains("prism") || low_n == "mote amp" || low_n == "sirocco" {
            return Some(MasteryCategory::Amps);
        }
        return None;
    }

    // K-Drives: only Decks/Boards grant mastery (not Engines/Fronts/Jets).
    if low_p.contains("/hoverboard/") {
        return if low_p.ends_with("deck") || !low_p.contains("/hoverboardparts/") {
            Some(MasteryCategory::Misc)
        } else {
            None
        };
    }

    if low_p.contains("/entratimech/") {
        return Some(MasteryCategory::Necramech);
    }
    if low_p.contains("/crewshipharnesses/") {
        return Some(MasteryCategory::Misc);
    }
    if low_p.contains("/powersuits/archwing/")
        || low_p.contains("/spacesuits/")
        || low_p.contains("/spaceguns/")
        || low_p.contains("/spacemelee/")
    {
        return Some(MasteryCategory::Archwing);
    }
    if low_p.contains("/sentinels/")
        || low_p.contains("/kubrowpet/")
        || low_p.contains("/catbrowpet/")
        || low_p.contains("/moapet")
        || low_p.contains("/zanukapet")
        || low_p.contains("/infestedpredator/")
    {
        return Some(MasteryCategory::Companions);
    }

    match item.category.as_str() {
        "Warframe" => Some(MasteryCategory::Warframes),
        "Primary" => Some(MasteryCategory::Primary),
        "Secondary" => Some(MasteryCategory::Secondary),
        "Melee" | "Weapon" => Some(MasteryCategory::Melee),
        "Companion" | "Sentinel" | "Pet" => Some(MasteryCategory::Companions),
        "Archwing" | "Archgun" | "Archmelee" => Some(MasteryCategory::Archwing),
        "Amp" | "Amps" => Some(MasteryCategory::Amps),
        "Necramech" => Some(MasteryCategory::Necramech),
        _ => None,
    }
}

/// Canonical deduplication key for Mastery equipment so alternate DE suit paths that represent
/// a single Warframe (e.g. Sirius & Orion's `SiriusSuit` / `OrionSuit` quest-choice variants)
/// collapse into one entry instead of double-counting mastery.
fn mastery_dedup_key(item: &CatalogItem) -> String {
    let low_p = item.internal_path.as_str().to_ascii_lowercase();
    if low_p.starts_with("/lotus/powersuits/siriusorion/") {
        return "sirius & orion".to_owned();
    }
    item.name_en.trim().to_ascii_lowercase()
}

// ============================================================================
// Inventory & Personal Profile Parsers (Pure)
// ============================================================================

/// Default known Star Chart totals when parsing node completions.
pub const DEFAULT_NORMAL_NODES: u32 = 250;
pub const DEFAULT_JUNCTIONS: u32 = 13;

/// Extra mastery-relevant data extracted directly from raw `inventory.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryMasteryExtras {
    pub player_level: Option<i32>,
    pub helminth_subsumed_paths: BTreeSet<String>,
    pub gilded_paths: BTreeSet<String>,
    pub archon_shards: ArchonShardSummary,
    pub intrinsics: Option<IntrinsicsProgress>,
    pub star_chart: Option<StarChartProgress>,
    pub incarnon: IncarnonInventoryState,
}

fn parse_archon_color_from_acc(raw: &str) -> Option<(ArchonShardColor, bool)> {
    let upper = raw.to_ascii_uppercase();
    let tauforged = upper.ends_with("_MYTHIC");
    let base = upper.trim_end_matches("_MYTHIC");
    let color = match base {
        "ACC_RED" => ArchonShardColor::Crimson,
        "ACC_YELLOW" => ArchonShardColor::Amber,
        "ACC_BLUE" => ArchonShardColor::Azure,
        "ACC_GREEN" => ArchonShardColor::Emerald,
        "ACC_ORANGE" => ArchonShardColor::Topaz,
        "ACC_PURPLE" => ArchonShardColor::Violet,
        _ => return None,
    };
    Some((color, tauforged))
}

fn parse_archon_color_from_misc_path(path: &str) -> Option<(ArchonShardColor, bool)> {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    let tauforged = leaf.ends_with("Mythic");
    let base = leaf.trim_end_matches("Mythic");
    let color = match base {
        "ArchonCrystalAmar" => ArchonShardColor::Crimson,
        "ArchonCrystalNira" => ArchonShardColor::Amber,
        "ArchonCrystalBoreal" => ArchonShardColor::Azure,
        "ArchonCrystalGreen" => ArchonShardColor::Emerald,
        "ArchonCrystalOrange" => ArchonShardColor::Topaz,
        "ArchonCrystalViolet" => ArchonShardColor::Violet,
        _ => return None,
    };
    Some((color, tauforged))
}

/// Extract Star Chart & Junction progress from a Warframe `Missions` array (`inventory.json` or `getProfileViewingData.php`).
pub fn parse_star_chart_from_missions(missions: &[Value]) -> StarChartProgress {
    let mut normal_nodes: HashSet<&str> = HashSet::new();
    let mut sp_nodes: HashSet<&str> = HashSet::new();
    let mut normal_junctions: HashSet<&str> = HashSet::new();
    let mut sp_junctions: HashSet<&str> = HashSet::new();

    for m in missions {
        let Some(tag) = m.get("Tag").and_then(Value::as_str) else {
            continue;
        };
        let completes = m.get("Completes").and_then(Value::as_i64).unwrap_or(0);
        let tier = m.get("Tier").and_then(Value::as_i64).unwrap_or(0);
        if completes <= 0 && tier <= 0 {
            continue;
        }
        let is_junction = tag.contains("Junction");
        let is_sol_node = tag.starts_with("SolNode") || tag.starts_with("SettlementNode");
        if is_junction {
            normal_junctions.insert(tag);
            if tier >= 1 {
                sp_junctions.insert(tag);
            }
        } else if is_sol_node {
            normal_nodes.insert(tag);
            if tier >= 1 {
                sp_nodes.insert(tag);
            }
        }
    }

    let normal_total = DEFAULT_NORMAL_NODES.max(normal_nodes.len() as u32);
    let sp_total = DEFAULT_NORMAL_NODES.max(sp_nodes.len() as u32);
    let junction_total = DEFAULT_JUNCTIONS.max(normal_junctions.len() as u32);
    let sp_junction_total = DEFAULT_JUNCTIONS.max(sp_junctions.len() as u32);

    StarChartProgress {
        normal: ProgressPair {
            done: normal_nodes.len() as u32,
            total: normal_total,
        },
        junctions: ProgressPair {
            done: normal_junctions.len() as u32,
            total: junction_total,
        },
        steel_path: ProgressPair {
            done: sp_nodes.len() as u32,
            total: sp_total,
        },
        steel_path_junctions: ProgressPair {
            done: sp_junctions.len() as u32,
            total: sp_junction_total,
        },
    }
}

/// Extract Railjack (50 max) & Duviri Drifter (40 max) Intrinsics from `PlayerSkills`.
pub fn parse_intrinsics_from_player_skills(skills: &Value) -> Option<IntrinsicsProgress> {
    let obj = skills.as_object()?;
    let get_u32 = |k: &str| {
        obj.get(k)
            .and_then(Value::as_u64)
            .map_or(0, |v| (v as u32).min(10))
    };
    let rj_keys = [
        "LPS_TACTICAL",
        "LPS_PILOTING",
        "LPS_GUNNERY",
        "LPS_ENGINEERING",
        "LPS_COMMAND",
    ];
    let drifter_keys = [
        "LPS_DRIFT_RIDING",
        "LPS_DRIFT_COMBAT",
        "LPS_DRIFT_OPPORTUNITY",
        "LPS_DRIFT_ENDURANCE",
    ];
    let rj_done: u32 = rj_keys.iter().map(|k| get_u32(k)).sum();
    let drifter_done: u32 = drifter_keys.iter().map(|k| get_u32(k)).sum();
    Some(IntrinsicsProgress {
        railjack: ProgressPair {
            done: rj_done,
            total: 50,
        },
        drifter: ProgressPair {
            done: drifter_done,
            total: 40,
        },
    })
}

/// Extract all Mastery-related extras from raw unwrapped `inventory.json`.
pub fn extract_inventory_mastery_extras(val: &Value) -> InventoryMasteryExtras {
    let player_level = val
        .get("PlayerLevel")
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    // 1. Helminth consumed suits (`InfestedFoundry.ConsumedSuits`).
    let mut helminth_subsumed_paths = BTreeSet::new();
    if let Some(consumed) = val
        .pointer("/InfestedFoundry/ConsumedSuits")
        .and_then(Value::as_array)
    {
        for entry in consumed {
            if let Some(raw) = entry
                .get("s")
                .or_else(|| entry.get("ItemType"))
                .and_then(Value::as_str)
            {
                let norm = InternalPath::normalize_lossy(raw);
                helminth_subsumed_paths.insert(norm.as_str().to_owned());
            }
        }
    }

    // 2. Gilded modular items (`Features` bit 0 set or `Gilded == true` or `Polarized > 0`).
    let mut gilded_paths = BTreeSet::new();
    for arr_key in [
        "LongGuns",
        "Pistols",
        "Melee",
        "OperatorAmps",
        "Hoverboards",
        "Sentinels",
        "KubrowPets",
        "MoaPets",
    ] {
        if let Some(arr) = val.get(arr_key).and_then(Value::as_array) {
            for item in arr {
                let Some(raw) = item.get("ItemType").and_then(Value::as_str) else {
                    continue;
                };
                let features = item.get("Features").and_then(Value::as_u64).unwrap_or(0);
                let polarized = item.get("Polarized").and_then(Value::as_i64).unwrap_or(0);
                let gilded_flag = item.get("Gilded").and_then(Value::as_bool).unwrap_or(false);
                // Modular builds store primary modular part in ModularParts or ItemType.
                let is_gilded = gilded_flag || (features & 1) != 0 || polarized > 0;
                if is_gilded {
                    let norm = InternalPath::normalize_lossy(raw);
                    gilded_paths.insert(norm.as_str().to_owned());
                    if let Some(parts) = item.get("ModularParts").and_then(Value::as_array) {
                        for p in parts {
                            if let Some(ps) = p.as_str() {
                                gilded_paths.insert(InternalPath::normalize_lossy(ps).into_inner());
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Archon Shards (socketed on Suits + loose in MiscItems).
    let mut installed_counts: BTreeMap<(ArchonShardColor, bool), u32> = BTreeMap::new();
    let mut unsocketed_counts: BTreeMap<(ArchonShardColor, bool), u32> = BTreeMap::new();
    let mut by_suit: BTreeMap<String, Vec<ArchonShardSlot>> = BTreeMap::new();
    let mut installed_total = 0u32;
    let mut unsocketed_total = 0u32;

    if let Some(suits) = val.get("Suits").and_then(Value::as_array) {
        for suit in suits {
            let Some(raw_suit) = suit.get("ItemType").and_then(Value::as_str) else {
                continue;
            };
            let Some(crystals) = suit.get("ArchonCrystalUpgrades").and_then(Value::as_array) else {
                continue;
            };
            let mut slots = Vec::new();
            for crystal in crystals {
                let color_str = crystal.get("Color").and_then(Value::as_str);
                let upgrade_type = crystal.get("UpgradeType").and_then(Value::as_str);
                if color_str.is_none() && upgrade_type.is_none() {
                    continue;
                }
                let parsed = color_str.and_then(parse_archon_color_from_acc);
                let (color, tauforged) = match parsed {
                    Some((c, t)) => {
                        *installed_counts.entry((c, t)).or_insert(0) += 1;
                        (Some(c), t)
                    }
                    None => (None, false),
                };
                installed_total += 1;
                slots.push(ArchonShardSlot { color, tauforged });
            }
            if !slots.is_empty() {
                let norm = InternalPath::normalize_lossy(raw_suit).into_inner();
                by_suit.entry(norm).or_default().extend(slots);
            }
        }
    }

    let mut spare_adapters: BTreeMap<String, i64> = BTreeMap::new();
    if let Some(misc) = val.get("MiscItems").and_then(Value::as_array) {
        for item in misc {
            let Some(raw) = item.get("ItemType").and_then(Value::as_str) else {
                continue;
            };
            let count = item.get("ItemCount").and_then(Value::as_i64).unwrap_or(1);
            let norm = InternalPath::normalize_lossy(raw);
            if let Some((color, tauforged)) = parse_archon_color_from_misc_path(norm.as_str()) {
                let c = count.max(0) as u32;
                *unsocketed_counts.entry((color, tauforged)).or_insert(0) += c;
                unsocketed_total += c;
            }
            if norm.as_str().contains("IncarnonAdapter")
                || norm.as_str().contains("IncarnonGenesis")
            {
                *spare_adapters.entry(norm.into_inner()).or_insert(0) += count.max(0);
            }
        }
    }

    let mut stock = Vec::new();
    for color in ArchonShardColor::ALL {
        for tauforged in [false, true] {
            let inst = installed_counts
                .get(&(color, tauforged))
                .copied()
                .unwrap_or(0);
            let unso = unsocketed_counts
                .get(&(color, tauforged))
                .copied()
                .unwrap_or(0);
            if inst > 0 || unso > 0 {
                stock.push(ArchonShardStock {
                    color,
                    tauforged,
                    installed: inst,
                    unsocketed: unso,
                });
            }
        }
    }
    let suits_with_shards = by_suit.len() as u32;
    let archon_shards = ArchonShardSummary {
        stock,
        installed_total,
        unsocketed_total,
        suits_with_shards,
        by_suit,
    };

    // 4. Intrinsics & Star Chart from inventory.
    let intrinsics = val
        .get("PlayerSkills")
        .and_then(parse_intrinsics_from_player_skills);
    let star_chart = val
        .get("Missions")
        .and_then(Value::as_array)
        .map(|arr| parse_star_chart_from_missions(arr));

    // 5. Incarnon evolutions (`EvolutionProgress`).
    let mut evolutions = BTreeMap::new();
    if let Some(evos) = val.get("EvolutionProgress").and_then(Value::as_array) {
        for row in evos {
            let Some(raw) = row.get("ItemType").and_then(Value::as_str) else {
                continue;
            };
            let rank = row.get("Rank").and_then(Value::as_i64).unwrap_or(0);
            let tier = (rank + 1).clamp(1, 5) as u8;
            let norm = InternalPath::normalize_lossy(raw).into_inner();
            let entry = evolutions.entry(norm).or_insert(0);
            if tier > *entry {
                *entry = tier;
            }
        }
    }

    InventoryMasteryExtras {
        player_level,
        helminth_subsumed_paths,
        gilded_paths,
        archon_shards,
        intrinsics,
        star_chart,
        incarnon: IncarnonInventoryState {
            evolutions,
            spare_adapters,
        },
    }
}

/// Parse DE's public `getProfileViewingData.php` payload into a `PersonalProfileSummary`.
pub fn parse_personal_profile_json(
    account_id: &str,
    raw_bytes: &[u8],
    synced_at_ms: i64,
) -> Result<PersonalProfileSummary, DomainError> {
    let root: Value = serde_json::from_slice(raw_bytes)
        .map_err(|e| DomainError::Parse(format!("invalid personal profile JSON: {e}")))?;

    let player = root
        .get("Results")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .unwrap_or(&root);

    let display_name = player
        .get("DisplayName")
        .or_else(|| player.get("displayName"))
        .and_then(Value::as_str)
        .map(|s| s.trim_end_matches('\u{e000}').to_owned())
        .filter(|s| !s.is_empty());

    let mastery_rank = player
        .get("PlayerLevel")
        .and_then(Value::as_i64)
        .map(|v| v as i32);

    let star_chart = player
        .get("Missions")
        .and_then(Value::as_array)
        .map_or_default(|arr| parse_star_chart_from_missions(arr));

    let intrinsics = player
        .get("PlayerSkills")
        .and_then(parse_intrinsics_from_player_skills)
        .unwrap_or_default();

    // Scans can appear under root.Stats.Scans or Results[0].Stats.Scans (and Stats.Enemies).
    let mut scans_by_type: BTreeMap<String, u32> = BTreeMap::new();
    for stats_parent in [Some(&root), Some(player)] {
        if let Some(stats) = stats_parent.and_then(|v| v.get("Stats")) {
            if let Some(scans_arr) = stats.get("Scans").and_then(Value::as_array) {
                for row in scans_arr {
                    if let Some(ty) = row.get("type").and_then(Value::as_str) {
                        let count = row.get("scans").and_then(Value::as_u64).unwrap_or(0) as u32;
                        let entry = scans_by_type.entry(ty.to_owned()).or_insert(0);
                        if count > *entry {
                            *entry = count;
                        }
                    }
                }
            }
            if let Some(enemies_arr) = stats.get("Enemies").and_then(Value::as_array) {
                for row in enemies_arr {
                    if let Some(ty) = row.get("type").and_then(Value::as_str)
                        && let Some(count) = row.get("scans").and_then(Value::as_u64)
                    {
                        let c = count as u32;
                        let entry = scans_by_type.entry(ty.to_owned()).or_insert(0);
                        if c > *entry {
                            *entry = c;
                        }
                    }
                }
            }
        }
    }

    let codex_scans = scans_by_type
        .into_iter()
        .map(|(internal_path, scans)| CodexScanEntry {
            internal_path,
            scans,
        })
        .collect();

    Ok(PersonalProfileSummary {
        account_id: account_id.to_owned(),
        display_name,
        mastery_rank,
        star_chart,
        intrinsics,
        codex_scans,
        synced_at_ms,
    })
}

// ============================================================================
// Static Incarnon & Codex Metadata Tables
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IncarnonKind {
    Genesis,
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IncarnonStatus {
    Unlocked,
    AdapterOwned,
    Missing,
}

/// 9-week Steel Path Duviri Circuit Incarnon Genesis rotation (exact Warframe weekly order).
pub const CIRCUIT_INCARNON_ROTATION: &[&[&str]] = &[
    &["Braton", "Lato", "Skana", "Paris", "Kunai"],
    &["Boar", "Gammacor", "Angstrum", "Gorgon", "Anku"],
    &["Bo", "Latron", "Furis", "Furax", "Strun"],
    &["Lex", "Magistar", "Boltor", "Bronco", "Ceramic Dagger"],
    &["Torid", "Dual Toxocyst", "Dual Ichor", "Miter", "Atomos"],
    &["Ack & Brunt", "Soma", "Vasto", "Nami Solo", "Burston"],
    &["Zylok", "Sibear", "Dread", "Despair", "Hate"],
    &["Dera", "Sybaris", "Cestra", "Sicarus", "Okina"],
    &["Vectis", "Stug", "Ballistica", "Destreza", "Obex"],
];

/// Native Incarnon weapons (Zariman & Sanctum Anatomica — no Genesis adapter required).
pub const NATIVE_INCARNON_WEAPONS: &[(&str, &str)] = &[
    ("Felarx", "Primary"),
    ("Phenmor", "Primary"),
    ("Laetum", "Secondary"),
    ("Onos", "Secondary"),
    ("Innodem", "Melee"),
    ("Praedos", "Melee"),
    ("Ruvox", "Melee"),
];

/// Determine the current week index (`0..CIRCUIT_INCARNON_ROTATION.len()`) matching live choices.
pub fn match_circuit_incarnon_week(live_choices: &[String]) -> Option<usize> {
    if live_choices.is_empty() {
        return None;
    }
    let normalized: HashSet<String> = live_choices
        .iter()
        .map(|s| normalize_incarnon_key(s))
        .collect();
    let mut best_idx = None;
    let mut best_hits = 0usize;
    for (idx, week) in CIRCUIT_INCARNON_ROTATION.iter().enumerate() {
        let hits = week
            .iter()
            .filter(|w| normalized.contains(&normalize_incarnon_key(w)))
            .count();
        if hits > best_hits {
            best_hits = hits;
            best_idx = Some(idx);
        }
    }
    if best_hits >= 2 { best_idx } else { None }
}

fn normalize_incarnon_key(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .replace(" incarnon genesis", "")
        .replace(" incarnon", "")
}

/// Normalize a weapon name to its base family for Incarnon matching (`"Braton Prime"` -> `"braton"`).
pub fn incarnon_weapon_family(name: &str) -> String {
    let mut s = name.trim().to_ascii_lowercase();
    for prefix in [
        "mk1-", "prisma ", "kuva ", "tenet ", "coda ", "carmine ", "sancti ", "telos ", "synoid ",
        "rakta ", "vaykor ", "secura ",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_owned();
        }
    }
    for suffix in [
        " prime",
        " vandal",
        " wraith",
        " umbra",
        " dex",
        " incarnon genesis",
    ] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.to_owned();
        }
    }
    s.trim().to_owned()
}

/// Classify a Codex enemy/object `InternalPath` into a display faction.
pub fn codex_faction_for_path(path: &str) -> &'static str {
    let low = path.to_ascii_lowercase();
    if low.contains("/grineer/") || low.contains("kuva") {
        "Grineer"
    } else if low.contains("/corpus/") || low.contains("amalgam") {
        "Corpus"
    } else if low.contains("/infested/") || low.contains("deimos") {
        "Infested"
    } else if low.contains("/orokin/") || low.contains("corrupted") {
        "Orokin"
    } else if low.contains("/sentients/") || low.contains("sentient") {
        "Sentient"
    } else if low.contains("/narmer/") {
        "Narmer"
    } else if low.contains("/murmur/") || low.contains("entratilab") || low.contains("indifference")
    {
        "The Murmur"
    } else if low.contains("/scaldra/") || low.contains("/techrot/") || low.contains("/1999/") {
        "1999"
    } else if low.contains("/duviri/") || low.contains("dax") {
        "Duviri"
    } else if low.contains("/objects/")
        || low.contains("crate")
        || low.contains("container")
        || low.contains("barrel")
    {
        "Objects"
    } else {
        "Other"
    }
}

/// Static scan requirement lookup for well-known Warframe Codex classes.
/// Returns `None` when unknown so the UI gracefully displays the raw scan count `N` without a fake denominator.
pub fn codex_required_scans(path: &str) -> Option<u32> {
    let low = path.to_ascii_lowercase();
    // Bosses / Assassins / Rare units (3 scans).
    if low.contains("boss")
        || low.contains("stalker")
        || low.contains("zanuka")
        || low.contains("gustrag")
        || low.contains("eidolon")
        || low.contains("orb")
        || low.contains("acolyte")
        || low.contains("jugger")
        || low.contains("bursa")
        || low.contains("manic")
        || low.contains("demolisher")
        || low.contains("thrax")
        || low.contains("necramech")
        || low.contains("archon")
        || low.contains("angel")
    {
        return Some(3);
    }
    // Eximus / Heavy / Special units (3–5 scans -> 5).
    if low.contains("eximus")
        || low.contains("heavy")
        || low.contains("bombard")
        || low.contains("napalm")
        || low.contains("nox")
        || low.contains("nullifier")
        || low.contains("tech")
        || low.contains("ancient")
    {
        return Some(5);
    }
    // Common infantry & objects (10–20 scans).
    if low.contains("/objects/") || low.contains("container") || low.contains("barrel") {
        return Some(10);
    }
    if low.contains("lancer")
        || low.contains("trooper")
        || low.contains("butcher")
        || low.contains("crewman")
        || low.contains("moa")
        || low.contains("osprey")
        || low.contains("charger")
        || low.contains("runner")
        || low.contains("leaper")
        || low.contains("crawler")
    {
        return Some(20);
    }
    None
}

// ============================================================================
// Mastery Projection Output Types
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComponentOwnershipState {
    Owned,
    Building,
    Blueprint,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasteryComponentEntry {
    pub internal_path: InternalPath,
    pub name: String,
    pub needed: i64,
    pub owned: i64,
    pub state: ComponentOwnershipState,
    pub wfm_slug: Option<String>,
    pub unit_price: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MasteryItemEntry {
    pub internal_path: InternalPath,
    pub name: String,
    pub category: MasteryCategory,
    pub status: MasteryStatus,
    pub rank: i32,
    pub max_rank: i32,
    pub affinity_xp: i64,
    pub mastery_xp_earned: i64,
    pub mastery_xp_total: i64,
    pub mastery_xp_remaining: i64,
    pub owned: bool,
    pub foundry_status: Option<FoundryStatus>,
    pub vaulted: bool,
    pub tradable: bool,
    pub is_prime: bool,
    pub mastery_req: i32,
    pub helminth_subsumed: Option<bool>,
    pub wfm_slug: Option<String>,
    pub root_price: Option<i64>,
    /// Strict missing-parts purchase cost (`min(fullSet, sum(missingParts))`), `None` if ANY missing part is unpriced.
    pub estimated_cost: Option<i64>,
    pub unpriced_missing_slugs: Vec<String>,
    pub components: Vec<MasteryComponentEntry>,
    pub parts_owned: usize,
    pub parts_total: usize,
    pub pinned: bool,
    pub archon_slots: Vec<ArchonShardSlot>,
    pub is_dojo_research: bool,
    pub market_credit_bp: Option<i64>,
    /// Names of other craftable items that consume this item as a crafting ingredient.
    pub used_in_recipes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MasteryCategoryCount {
    pub mastered: usize,
    pub in_progress: usize,
    pub missing: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MasteryOverviewSummary {
    pub rank: i32,
    pub rank_label: String,
    pub total_mr_xp: i64,
    pub xp_into_rank: i64,
    pub xp_for_next: i64,
    pub xp_needed: i64,
    pub progress: f32,
    pub profile_authoritative: bool,
    pub profile_synced_at_ms: Option<i64>,
    pub claimable_foundry_xp: i64,
    pub in_progress_foundry_xp: i64,
    pub projected_rank_with_claimable: Option<i32>,
    pub mastered_count: usize,
    pub in_progress_count: usize,
    pub missing_count: usize,
    pub total_count: usize,
    pub subsumed_count: usize,
    pub by_category: BTreeMap<MasteryCategory, MasteryCategoryCount>,
    pub star_chart: StarChartProgress,
    pub intrinsics: IntrinsicsProgress,
    pub archon_shards: ArchonShardSummary,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IncompleteSetEntry {
    pub item_index: usize,
    pub internal_path: InternalPath,
    pub name: String,
    pub parts_owned: usize,
    pub parts_total: usize,
    pub missing_parts: usize,
    pub estimated_cost: Option<i64>,
    pub vaulted: bool,
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadmapAccessKind {
    Easy(MasteryRoadmapTier),
    StarChart,
    Intrinsic,
    Relics,
    Platinum,
}

impl RoadmapAccessKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Easy(MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40) => "Owned · Level Up",
            Self::Easy(MasteryRoadmapTier::ReadyToGild) => "Ready to Gild",
            Self::Easy(MasteryRoadmapTier::Claimable) => "Claimable in Foundry",
            Self::Easy(MasteryRoadmapTier::Building) => "Crafting in Foundry",
            Self::Easy(MasteryRoadmapTier::Buildable) => "Can Build Now",
            Self::Easy(MasteryRoadmapTier::PartsBuilding) => "Parts Crafting",
            Self::Easy(MasteryRoadmapTier::CraftParts) => "Craft Parts",
            Self::Easy(MasteryRoadmapTier::MarketCreditBp) => "Market Credit BP",
            Self::StarChart => "Star Chart",
            Self::Intrinsic => "Intrinsic",
            Self::Relics => "From Relics",
            Self::Platinum => "With Platinum",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoadmapEntry {
    /// Index into `MasteryProjection.items` (`None` for synthetic Intrinsic rows).
    pub item_index: Option<usize>,
    pub internal_path: InternalPath,
    pub name: String,
    pub category_label: String,
    pub access: RoadmapAccessKind,
    pub mastery_xp_remaining: i64,
    pub mastery_req: i32,
    pub is_dojo_research: bool,
    pub rank: i32,
    pub max_rank: i32,
    pub parts_owned: usize,
    pub parts_total: usize,
    pub components: Vec<MasteryComponentEntry>,
    pub relic_probability: Option<f64>,
    pub relevant_relic_count: usize,
    pub estimated_cost: Option<i64>,
    pub xp_per_platinum: Option<f64>,
    pub pinned: bool,
    pub detail_subtitle: String,
    pub used_in_recipes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MasteryRoadmapProjection {
    pub easy_xp: i64,
    pub easy_potential_rank: Option<i32>,
    pub relic_xp: i64,
    pub buyable_xp: i64,
    pub best_value_name: Option<String>,
    pub best_value_xp_per_plat: Option<f64>,
    pub best_value_cost: Option<i64>,
    pub easy: Vec<RoadmapEntry>,
    pub relics: Vec<RoadmapEntry>,
    pub platinum_priced: Vec<RoadmapEntry>,
    pub platinum_unpriced: Vec<RoadmapEntry>,
    pub missing_price_slugs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombinedMaterialRow {
    pub internal_path: InternalPath,
    pub name: String,
    pub owned: i64,
    pub needed: i64,
    pub missing: i64,
    pub is_credits: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlannedMasteryItem {
    pub item_index: Option<usize>,
    pub internal_path: InternalPath,
    pub name: String,
    pub mastery_xp_remaining: i64,
    pub has_recipe: bool,
    pub craftable_now: bool,
    pub completeness: f32,
    pub credits: i64,
    pub components: Vec<MasteryComponentEntry>,
    pub missing_resources: Vec<CombinedMaterialRow>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MasteryPlanProjection {
    pub items: Vec<PlannedMasteryItem>,
    pub craftable_count: usize,
    pub total_xp: i64,
    pub total_credits: i64,
    pub owned_credits: i64,
    pub materials: Vec<CombinedMaterialRow>,
    /// Pinned items that are now fully mastered and not in `keep_mastered` -> `(path, name)`.
    pub newly_mastered_pins: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexEntryView {
    pub internal_path: String,
    pub name: String,
    pub faction: &'static str,
    pub scans: u32,
    pub required: Option<u32>,
    pub complete: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncarnonEntryView {
    pub kind: IncarnonKind,
    pub name: String,
    pub slot: &'static str,
    pub internal_path: Option<InternalPath>,
    /// Preferred catalog item path for the card's artwork (Incarnon Genesis adapter for Genesis
    /// entries when present in the catalog, otherwise the weapon's `internal_path`).
    pub icon_path: Option<InternalPath>,
    pub status: IncarnonStatus,
    pub weapon_owned: bool,
    pub blueprint_owned: bool,
    pub adapter_count: i64,
    pub evolution: Option<u8>,
    /// `Some(0)` = active this week, `Some(1)` = next week, `Some(n)` = in `n` weeks.
    pub circuit_weeks: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MasteryProjection {
    pub summary: MasteryOverviewSummary,
    pub items: Vec<MasteryItemEntry>,
    pub incomplete_sets: Vec<IncompleteSetEntry>,
    pub roadmap: MasteryRoadmapProjection,
    pub plan: MasteryPlanProjection,
    pub codex: Vec<CodexEntryView>,
    pub incarnon: Vec<IncarnonEntryView>,
    /// Needed reward internal paths (for Relics `Contains Needed Reward` & Safe-to-Sell `pinnedGoal`).
    pub needed_reward_paths: BTreeSet<String>,
}

// ============================================================================
// Pure Projection Engine
// ============================================================================

pub struct MasteryProjectionInput<'a, FPrice>
where
    FPrice: Fn(&str) -> Option<i64>,
{
    pub catalog_items: &'a [CatalogItem],
    pub catalog_recipes: &'a [CatalogRecipe],
    pub catalog_relics: &'a [CatalogRelic],
    pub holdings: &'a [InventoryHolding],
    pub pending_recipes: &'a [PendingRecipe],
    pub mastery_xp: &'a [MasteryXpRecord],
    pub owned_credits: i64,
    pub personal_profile: Option<&'a PersonalProfileSummary>,
    pub inventory_extras: &'a InventoryMasteryExtras,
    pub circuit_incarnons: &'a [String],
    pub price_for_slug: FPrice,
    pub mastery_plan_pins: &'a BTreeSet<String>,
    pub mastery_plan_keep_mastered: &'a BTreeSet<String>,
    pub hide_founder: bool,
    pub squad_size: usize,
    pub now_ms: i64,
}

fn humanize_path_tail(path: &str) -> String {
    let tail = path.rsplit('/').next().unwrap_or(path);
    let mut out = String::with_capacity(tail.len() + 8);
    let mut prev_lower = false;
    for ch in tail.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            prev_lower = false;
            continue;
        }
        if ch.is_ascii_uppercase() && prev_lower && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
        out.push(ch);
        prev_lower = ch.is_ascii_lowercase();
    }
    out.trim().to_owned()
}

fn wfm_slug_from_item(item: &CatalogItem) -> Option<String> {
    item.extra
        .get("wfm_slug")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if item.tradable {
                let slug = item
                    .name_en
                    .to_ascii_lowercase()
                    .replace('&', "and")
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>();
                let compact = slug
                    .split('_')
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join("_");
                if compact.is_empty() {
                    None
                } else if item.name_en.contains("Prime") && !compact.ends_with("_set") {
                    Some(format!("{compact}_set"))
                } else {
                    Some(compact)
                }
            } else {
                None
            }
        })
}

fn is_raw_resource_path(path: &str) -> bool {
    path.contains("/MiscItems/")
        || path.contains("/Research/")
        || path.contains("/Gameplay/")
        || path.contains("/Items/MiscItems/")
        || path.contains("/FusionCore")
}

/// Compute the complete, pure `MasteryProjection` for all 5 sub-tabs and header summaries.
pub fn compute_mastery_projection<FPrice>(
    input: &MasteryProjectionInput<'_, FPrice>,
) -> MasteryProjection
where
    FPrice: Fn(&str) -> Option<i64>,
{
    let items_by_path: HashMap<&str, &CatalogItem> = input
        .catalog_items
        .iter()
        .map(|it| (it.internal_path.as_str(), it))
        .collect();

    let recipes_by_result: BTreeMap<InternalPath, CatalogRecipe> = input
        .catalog_recipes
        .iter()
        .map(|r| (r.result_path.clone(), r.clone()))
        .collect();

    let mut recipe_by_result_ref: HashMap<&str, &CatalogRecipe> = HashMap::new();
    let mut recipe_by_bp_ref: HashMap<&str, &CatalogRecipe> = HashMap::new();
    let mut used_in_map: HashMap<&str, Vec<String>> = HashMap::new();
    for r in input.catalog_recipes {
        recipe_by_result_ref
            .entry(r.result_path.as_str())
            .or_insert(r);
        recipe_by_bp_ref.entry(r.recipe_path.as_str()).or_insert(r);
        if let Some(res_item) = items_by_path.get(r.result_path.as_str())
            && !res_item.name_en.is_empty()
        {
            for ing in &r.ingredients {
                let list = used_in_map.entry(ing.ingredient_path.as_str()).or_default();
                if !list.contains(&res_item.name_en) {
                    list.push(res_item.name_en.clone());
                }
            }
        }
    }

    // Aggregate inventory holdings into lookup maps.
    let mut owned_pool: BTreeMap<InternalPath, i64> = BTreeMap::new();
    let mut owned_equipment_paths: HashSet<String> = HashSet::new();
    let mut owned_equipment_xp: HashMap<String, i64> = HashMap::new();
    let mut owned_equipment_forma: HashMap<String, i32> = HashMap::new();
    let mut owned_relics: BTreeMap<String, Vec<(RelicRefinement, usize)>> = BTreeMap::new();

    for h in input.holdings {
        let p = h.internal_path.as_str();
        *owned_pool.entry(h.internal_path.clone()).or_insert(0) += h.quantity.max(0);
        if matches!(
            h.category.as_str(),
            "Warframe"
                | "Primary"
                | "Secondary"
                | "Melee"
                | "Companion"
                | "Archwing"
                | "Archgun"
                | "Archmelee"
                | "Amp"
                | "Necramech"
                | "KDrive"
                | "Plexus"
        ) {
            owned_equipment_paths.insert(p.to_owned());
            if let Some(xp) = h.xp {
                let entry = owned_equipment_xp.entry(p.to_owned()).or_insert(0);
                if xp > *entry {
                    *entry = xp;
                }
            }
            if let Some(f) = h.forma_count.or(h.polarized) {
                let entry = owned_equipment_forma.entry(p.to_owned()).or_insert(0);
                if f > *entry {
                    *entry = f;
                }
            }
        }
        if h.category.eq_ignore_ascii_case("Relic")
            || p.to_ascii_lowercase().contains("voidprojection")
        {
            let refi = match h.subtype.trim().to_ascii_lowercase().as_str() {
                "exceptional" => RelicRefinement::Exceptional,
                "flawless" => RelicRefinement::Flawless,
                "radiant" => RelicRefinement::Radiant,
                _ => RelicRefinement::Intact,
            };
            if h.quantity > 0 {
                owned_relics
                    .entry(p.to_owned())
                    .or_default()
                    .push((refi, h.quantity as usize));
            }
        }
    }

    // Index pending Foundry builds by result path & recipe path.
    let mut pending_claimable: HashSet<String> = HashSet::new();
    let mut pending_building: HashSet<String> = HashSet::new();
    for pr in input.pending_recipes {
        let is_claimable = pr.completion_at_ms > 0 && pr.completion_at_ms <= input.now_ms;
        let target = if is_claimable {
            &mut pending_claimable
        } else {
            &mut pending_building
        };
        target.insert(pr.internal_path.as_str().to_owned());
        if let Some(rec) = recipe_by_bp_ref.get(pr.internal_path.as_str()) {
            target.insert(rec.result_path.as_str().to_owned());
        }
    }

    let xp_by_path: HashMap<&str, &MasteryXpRecord> = input
        .mastery_xp
        .iter()
        .map(|m| (m.internal_path.as_str(), m))
        .collect();

    // Helminth subsumed family set from both MasteryXpRecord and InventoryMasteryExtras.
    let mut subsumed_families: HashSet<String> = HashSet::new();
    for rec in input.mastery_xp {
        if rec.helminth_subsumed {
            let name = items_by_path.get(rec.internal_path.as_str()).map_or_else(
                || humanize_path_tail(rec.internal_path.as_str()),
                |i| i.name_en.clone(),
            );
            subsumed_families.insert(warframe_family_key(&name));
        }
    }
    for path in &input.inventory_extras.helminth_subsumed_paths {
        let name = items_by_path
            .get(path.as_str())
            .map_or_else(|| humanize_path_tail(path), |i| i.name_en.clone());
        subsumed_families.insert(warframe_family_key(&name));
    }

    // Group classified catalog items by canonical deduplication key so alternate DE paths
    // for the same Warframe/weapon (e.g. Sirius & Orion's `SiriusSuit` / `OrionSuit`, or
    // legacy seed rows alongside live DE entries) collapse to one canonical entry while
    // preserving XP/ownership/recipes across alias paths.
    let mut group_order: Vec<Vec<(&CatalogItem, MasteryCategory)>> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    for item in input.catalog_items {
        let Some(cat) = classify_mastery_category(item) else {
            continue;
        };
        let key = mastery_dedup_key(item);
        if key.is_empty() {
            continue;
        }
        if let Some(&idx) = group_index.get(&key) {
            group_order[idx].push((item, cat));
        } else {
            let idx = group_order.len();
            group_index.insert(key, idx);
            group_order.push(vec![(item, cat)]);
        }
    }

    // Build catalog MasteryItemEntry list.
    let mut items = Vec::new();
    let mut by_category: BTreeMap<MasteryCategory, MasteryCategoryCount> = BTreeMap::new();
    for cat in MasteryCategory::ALL {
        by_category.insert(cat, MasteryCategoryCount::default());
    }

    let mut total_gear_mr_xp = 0i64;
    let mut claimable_foundry_xp = 0i64;
    let mut in_progress_foundry_xp = 0i64;
    let mut mastered_count = 0usize;
    let mut in_progress_count = 0usize;
    let mut missing_count = 0usize;

    for group in group_order {
        let &(item, cat) = group
            .iter()
            .max_by(|(a, _), (b, _)| {
                let score = |it: &CatalogItem| {
                    let p = it.internal_path.as_str();
                    let has_recipe = recipe_by_result_ref.contains_key(p);
                    let has_progress =
                        owned_equipment_paths.contains(p) || xp_by_path.contains_key(p);
                    let has_live_tex = it
                        .texture_path
                        .as_deref()
                        .is_some_and(|t| t.contains("!00_"));
                    (has_recipe, has_progress, has_live_tex)
                };
                score(a)
                    .cmp(&score(b))
                    .then_with(|| b.internal_path.as_str().cmp(a.internal_path.as_str()))
            })
            .expect("non-empty mastery group");

        let path_str = item.internal_path.as_str();
        let rec = group
            .iter()
            .filter_map(|(it, _)| xp_by_path.get(it.internal_path.as_str()).copied())
            .max_by_key(|r| (r.mastered, r.xp));
        let owned = group
            .iter()
            .any(|(it, _)| owned_equipment_paths.contains(it.internal_path.as_str()));

        if input.hide_founder && is_founder_item(&item.name_en) && !owned && rec.is_none() {
            continue;
        }

        let is_6k = is_6k_mastery_item(path_str, cat);
        let rank40 = is_rank_40_item(path_str, &item.name_en, item.max_rank);
        let max_rank = if rank40 { 40 } else { 30 };
        let modular = is_modular_gildable(path_str, &item.name_en);

        let xp_from_info = rec.map_or(0, |r| r.xp);
        let xp_from_owned = group
            .iter()
            .filter_map(|(it, _)| owned_equipment_xp.get(it.internal_path.as_str()).copied())
            .max()
            .unwrap_or(0);
        let affinity_xp = xp_from_info.max(xp_from_owned);

        let gilded = !modular
            || rec.is_some_and(|r| r.gilded || r.xp > 0)
            || group.iter().any(|(it, _)| {
                input
                    .inventory_extras
                    .gilded_paths
                    .contains(it.internal_path.as_str())
            });

        // Rank-40 cap depends on Forma count when owned (30 + 2*forma up to 40), or XPInfo directly.
        let raw_rank = equipment_rank_from_affinity(affinity_xp, is_6k, max_rank);
        let rank = if rank40 && xp_from_info == 0 {
            let forma = group
                .iter()
                .filter_map(|(it, _)| {
                    owned_equipment_forma
                        .get(it.internal_path.as_str())
                        .copied()
                })
                .max()
                .unwrap_or(0);
            raw_rank.min((30 + 2 * forma).min(40))
        } else {
            raw_rank
        };

        let xp_per_rank = if is_6k { 200i64 } else { 100i64 };
        let mastery_xp_total = i64::from(max_rank) * xp_per_rank;

        let (status, mastery_xp_earned) = if modular && !gilded && owned {
            if raw_rank >= 30 {
                (MasteryStatus::Ungilded, 0)
            } else {
                (MasteryStatus::InProgress, 0)
            }
        } else if rank >= max_rank || (rec.is_some_and(|r| r.mastered) && !rank40) {
            (MasteryStatus::Mastered, mastery_xp_total)
        } else if rank40 && rank >= 30 {
            (
                MasteryStatus::PartiallyMastered,
                i64::from(rank) * xp_per_rank,
            )
        } else if rank > 0 || owned {
            (MasteryStatus::InProgress, i64::from(rank) * xp_per_rank)
        } else {
            (MasteryStatus::Missing, 0)
        };
        let mastery_xp_remaining = (mastery_xp_total - mastery_xp_earned).max(0);
        total_gear_mr_xp += mastery_xp_earned;

        // Foundry status & component breakdown.
        let is_claimable = group
            .iter()
            .any(|(it, _)| pending_claimable.contains(it.internal_path.as_str()));
        let is_building = !is_claimable
            && group
                .iter()
                .any(|(it, _)| pending_building.contains(it.internal_path.as_str()));
        let recipe = recipe_by_result_ref.get(path_str).copied().or_else(|| {
            group
                .iter()
                .find_map(|(it, _)| recipe_by_result_ref.get(it.internal_path.as_str()).copied())
        });

        let foundry_status = if is_claimable {
            Some(FoundryStatus::Claimable)
        } else if is_building {
            Some(FoundryStatus::InProgress)
        } else if let Some(r) = recipe {
            let bp_owned = owned_pool.get(&r.recipe_path).copied().unwrap_or(0) > 0;
            if bp_owned {
                Some(evaluate_foundry_buildability(
                    r,
                    &recipes_by_result,
                    &owned_pool,
                    false,
                    false,
                ))
            } else {
                None
            }
        } else {
            None
        };

        if status != MasteryStatus::Mastered {
            if is_claimable {
                claimable_foundry_xp += mastery_xp_remaining;
            } else if is_building {
                in_progress_foundry_xp += mastery_xp_remaining;
            }
        }

        let is_prime = item.name_en.contains("Prime");
        let wfm_slug = wfm_slug_from_item(item);
        let root_price = wfm_slug.as_deref().and_then(&input.price_for_slug);

        let mut components = Vec::new();
        let mut unpriced_missing_slugs = Vec::new();
        if let Some(r) = recipe {
            // Include the main blueprint as a component for Prime/craftable sets when tradable or prime.
            if is_prime {
                let bp_owned = owned_pool.get(&r.recipe_path).copied().unwrap_or(0);
                let bp_state = if bp_owned > 0 {
                    ComponentOwnershipState::Owned
                } else {
                    ComponentOwnershipState::Missing
                };
                let bp_slug = items_by_path
                    .get(r.recipe_path.as_str())
                    .and_then(|ci| wfm_slug_from_item(ci))
                    .or_else(|| wfm_slug.as_deref().map(|s| s.replace("_set", "_blueprint")));
                let bp_price = bp_slug.as_deref().and_then(&input.price_for_slug);
                components.push(MasteryComponentEntry {
                    internal_path: r.recipe_path.clone(),
                    name: format!("{} Blueprint", item.name_en),
                    needed: 1,
                    owned: bp_owned,
                    state: bp_state,
                    wfm_slug: bp_slug,
                    unit_price: bp_price,
                });
            }

            for ing in &r.ingredients {
                let ing_path = ing.ingredient_path.as_str();
                if is_raw_resource_path(ing_path) && is_prime {
                    // For Prime sets, keep component dots focused on Prime parts (not Orokin Cells).
                    continue;
                }
                let have_built = owned_pool.get(&ing.ingredient_path).copied().unwrap_or(0);
                let sub_recipe = recipe_by_result_ref.get(ing_path).copied();
                let have_bp = sub_recipe
                    .and_then(|sr| owned_pool.get(&sr.recipe_path).copied())
                    .unwrap_or(0);
                let building = pending_building.contains(ing_path)
                    || pending_claimable.contains(ing_path)
                    || sub_recipe.is_some_and(|sr| {
                        pending_building.contains(sr.recipe_path.as_str())
                            || pending_claimable.contains(sr.recipe_path.as_str())
                    });
                let state = if have_built >= ing.count {
                    ComponentOwnershipState::Owned
                } else if building {
                    ComponentOwnershipState::Building
                } else if have_bp > 0 && have_built + have_bp >= ing.count {
                    ComponentOwnershipState::Blueprint
                } else {
                    ComponentOwnershipState::Missing
                };
                let comp_item = items_by_path.get(ing_path).copied();
                let comp_name =
                    comp_item.map_or_else(|| humanize_path_tail(ing_path), |ci| ci.name_en.clone());
                let comp_slug = comp_item.and_then(wfm_slug_from_item).or_else(|| {
                    sub_recipe
                        .and_then(|sr| items_by_path.get(sr.recipe_path.as_str()).copied())
                        .and_then(wfm_slug_from_item)
                });
                let unit_price = comp_slug.as_deref().and_then(&input.price_for_slug);
                components.push(MasteryComponentEntry {
                    internal_path: ing.ingredient_path.clone(),
                    name: comp_name,
                    needed: ing.count,
                    owned: have_built.max(if state == ComponentOwnershipState::Blueprint {
                        have_bp
                    } else {
                        0
                    }),
                    state,
                    wfm_slug: comp_slug,
                    unit_price,
                });
            }
        }

        // Strict missing-part purchase cost: if ANY missing component lacks a cached price,
        // treat the item as unpriced (never quote a partial sum or full-set price for one missing part).
        let missing_comps: Vec<&MasteryComponentEntry> = components
            .iter()
            .filter(|c| c.state == ComponentOwnershipState::Missing)
            .collect();
        let estimated_cost = if components.is_empty() {
            if item.tradable
                && root_price.is_none()
                && let Some(ref s) = wfm_slug
            {
                unpriced_missing_slugs.push(s.clone());
            }
            root_price
        } else if missing_comps.is_empty() {
            None
        } else {
            let mut sum = 0i64;
            let mut all_priced = true;
            for mc in &missing_comps {
                let deficit = (mc.needed - mc.owned).max(1);
                match mc.unit_price {
                    Some(p) if p > 0 => sum += p * deficit,
                    _ => {
                        all_priced = false;
                        if let Some(ref s) = mc.wfm_slug {
                            unpriced_missing_slugs.push(s.clone());
                        }
                    }
                }
            }
            if all_priced {
                Some(match root_price {
                    Some(rp) if rp > 0 => rp.min(sum),
                    _ => sum,
                })
            } else {
                None
            }
        };

        let parts_total = components.len();
        let parts_owned = components
            .iter()
            .filter(|c| c.state != ComponentOwnershipState::Missing)
            .count();

        let helminth_subsumed = if is_subsumable_warframe(&item.name_en, cat) {
            Some(subsumed_families.contains(&warframe_family_key(&item.name_en)))
        } else {
            None
        };

        let is_dojo_research = recipe.is_some_and(|r| {
            r.extra
                .get("source")
                .and_then(Value::as_str)
                .is_some_and(|s| s.to_ascii_lowercase().contains("dojo"))
                || r.recipe_path.as_str().contains("/ClanTech/")
        });
        let market_credit_bp = recipe.and_then(|r| {
            if !is_prime && !is_dojo_research && r.build_price.is_some_and(|p| p > 0) {
                r.build_price
            } else {
                None
            }
        });

        let pinned = group
            .iter()
            .any(|(it, _)| input.mastery_plan_pins.contains(it.internal_path.as_str()));
        let archon_slots = input
            .inventory_extras
            .archon_shards
            .by_suit
            .get(path_str)
            .or_else(|| {
                group.iter().find_map(|(it, _)| {
                    input
                        .inventory_extras
                        .archon_shards
                        .by_suit
                        .get(it.internal_path.as_str())
                })
            })
            .cloned()
            .unwrap_or_default();

        // Update category & overall counters.
        if let Some(cc) = by_category.get_mut(&cat) {
            cc.total += 1;
            match status {
                MasteryStatus::Mastered => {
                    cc.mastered += 1;
                    mastered_count += 1;
                }
                MasteryStatus::InProgress
                | MasteryStatus::PartiallyMastered
                | MasteryStatus::Ungilded => {
                    cc.in_progress += 1;
                    in_progress_count += 1;
                }
                MasteryStatus::Missing => {
                    cc.missing += 1;
                    missing_count += 1;
                }
            }
        }

        items.push(MasteryItemEntry {
            internal_path: item.internal_path.clone(),
            name: item.name_en.clone(),
            category: cat,
            status,
            rank,
            max_rank,
            affinity_xp,
            mastery_xp_earned,
            mastery_xp_total,
            mastery_xp_remaining,
            owned,
            foundry_status,
            vaulted: item.vaulted,
            tradable: item.tradable || is_prime,
            is_prime,
            mastery_req: item.mastery_req.unwrap_or(0),
            helminth_subsumed,
            wfm_slug,
            root_price,
            estimated_cost,
            unpriced_missing_slugs,
            components,
            parts_owned,
            parts_total,
            pinned,
            archon_slots,
            is_dojo_research,
            market_credit_bp,
            used_in_recipes: used_in_map.get(path_str).cloned().unwrap_or_default(),
        });
    }

    // Reconcile Star Chart, Intrinsics, and Authoritative MR.
    let profile_star_chart = input
        .personal_profile
        .filter(|p| p.star_chart.has_any())
        .map(|p| p.star_chart.clone());
    let star_chart = profile_star_chart
        .or_else(|| input.inventory_extras.star_chart.clone())
        .unwrap_or_default();

    let profile_intrinsics = input
        .personal_profile
        .filter(|p| p.intrinsics.has_any())
        .map(|p| p.intrinsics.clone());
    let intrinsics = profile_intrinsics
        .or_else(|| input.inventory_extras.intrinsics.clone())
        .unwrap_or_default();

    // Approximate Star Chart XP: ~60 XP/node + 1,000 XP/junction (Normal + Steel Path).
    let approx_star_chart_xp = i64::from(star_chart.normal.done + star_chart.steel_path.done) * 63
        + i64::from(star_chart.junctions.done + star_chart.steel_path_junctions.done) * 1_000;
    let computed_total_xp = total_gear_mr_xp + intrinsics.mastery_xp() + approx_star_chart_xp;

    let authoritative_mr = input
        .personal_profile
        .and_then(|p| p.mastery_rank)
        .or(input.inventory_extras.player_level);
    let profile_authoritative = input
        .personal_profile
        .is_some_and(|p| p.mastery_rank.is_some() || p.synced_at_ms > 0);

    let (calc_rank, _, _) = mastery_rank_from_xp(computed_total_xp);
    let rank = authoritative_mr.unwrap_or(calc_rank);
    let floor_xp = mastery_xp_for_rank(rank);
    let next_xp = mastery_xp_for_rank(rank + 1);
    let total_mr_xp = computed_total_xp.max(floor_xp);
    let xp_into_rank = (total_mr_xp - floor_xp).max(0);
    let xp_for_next = (next_xp - floor_xp).max(1);
    let xp_needed = (next_xp - total_mr_xp).max(0);
    let progress = (xp_into_rank as f32 / xp_for_next as f32).clamp(0.0, 1.0);

    let projected_rank_with_claimable = if claimable_foundry_xp > 0 {
        let (proj_r, _, _) = mastery_rank_from_xp(total_mr_xp + claimable_foundry_xp);
        if proj_r > rank { Some(proj_r) } else { None }
    } else {
        None
    };

    let subsumed_count = items
        .iter()
        .filter(|it| it.helminth_subsumed == Some(true))
        .count();

    let summary = MasteryOverviewSummary {
        rank,
        rank_label: format_mastery_rank_label(rank),
        total_mr_xp,
        xp_into_rank,
        xp_for_next,
        xp_needed,
        progress,
        profile_authoritative,
        profile_synced_at_ms: input.personal_profile.map(|p| p.synced_at_ms),
        claimable_foundry_xp,
        in_progress_foundry_xp,
        projected_rank_with_claimable,
        mastered_count,
        in_progress_count,
        missing_count,
        total_count: items.len(),
        subsumed_count,
        by_category,
        star_chart: star_chart.clone(),
        intrinsics: intrinsics.clone(),
        archon_shards: input.inventory_extras.archon_shards.clone(),
    };

    // Build Incomplete Sets (unmastered Prime items with >= 1 owned part and >= 1 missing part).
    let mut incomplete_sets: Vec<IncompleteSetEntry> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, it)| {
            if !it.is_prime || it.status == MasteryStatus::Mastered || it.parts_total == 0 {
                return None;
            }
            let missing = it.parts_total.saturating_sub(it.parts_owned);
            if it.parts_owned == 0 || missing == 0 {
                return None;
            }
            Some(IncompleteSetEntry {
                item_index: idx,
                internal_path: it.internal_path.clone(),
                name: it.name.clone(),
                parts_owned: it.parts_owned,
                parts_total: it.parts_total,
                missing_parts: missing,
                estimated_cost: it.estimated_cost,
                vaulted: it.vaulted,
                pinned: it.pinned,
            })
        })
        .collect();
    incomplete_sets.sort_by(|a, b| {
        a.missing_parts
            .cmp(&b.missing_parts)
            .then_with(|| {
                a.estimated_cost
                    .unwrap_or(i64::MAX)
                    .cmp(&b.estimated_cost.unwrap_or(i64::MAX))
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    // Build Mastery Roadmap (Easy + From Relics + With Platinum).
    let roadmap = build_roadmap(
        &items,
        input.catalog_relics,
        &owned_relics,
        &star_chart,
        &intrinsics,
        rank,
        total_mr_xp,
        input.squad_size.clamp(1, 4),
    );

    // Build Mastery Plan (`Planned` tab).
    let plan = build_mastery_plan(
        &items,
        &items_by_path,
        &recipe_by_result_ref,
        &owned_pool,
        input.owned_credits,
        input.mastery_plan_pins,
        input.mastery_plan_keep_mastered,
    );

    // Build needed reward paths for Relics `Contains Needed Reward` & Safe-to-Sell.
    let mut needed_reward_paths = BTreeSet::new();
    for it in &items {
        if it.pinned && it.status != MasteryStatus::Mastered {
            needed_reward_paths.insert(it.internal_path.as_str().to_owned());
            for comp in &it.components {
                if comp.state == ComponentOwnershipState::Missing {
                    needed_reward_paths.insert(comp.internal_path.as_str().to_owned());
                }
            }
        }
    }

    // Build Codex view rows.
    let codex = build_codex_entries(input.personal_profile);

    // Build Incarnon view rows.
    let incarnon = build_incarnon_entries(
        input.catalog_items,
        input.catalog_recipes,
        &owned_equipment_paths,
        &owned_pool,
        &input.inventory_extras.incarnon,
        input.circuit_incarnons,
    );

    MasteryProjection {
        summary,
        items,
        incomplete_sets,
        roadmap,
        plan,
        codex,
        incarnon,
        needed_reward_paths,
    }
}

fn classify_easy_tier(item: &MasteryItemEntry) -> Option<MasteryRoadmapTier> {
    if item.status == MasteryStatus::Mastered || item.mastery_xp_remaining <= 0 {
        return None;
    }
    if item.status == MasteryStatus::Ungilded {
        return Some(MasteryRoadmapTier::ReadyToGild);
    }
    if item.owned || item.status == MasteryStatus::PartiallyMastered {
        return Some(MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40);
    }
    match item.foundry_status {
        Some(FoundryStatus::Claimable) => return Some(MasteryRoadmapTier::Claimable),
        Some(FoundryStatus::InProgress) => return Some(MasteryRoadmapTier::Building),
        Some(FoundryStatus::ReadyDirect) => return Some(MasteryRoadmapTier::Buildable),
        Some(FoundryStatus::ReadyChain) => return Some(MasteryRoadmapTier::CraftParts),
        _ => {}
    }
    if !item.components.is_empty() {
        let has_building = item
            .components
            .iter()
            .any(|c| c.state == ComponentOwnershipState::Building);
        let has_missing = item
            .components
            .iter()
            .any(|c| c.state == ComponentOwnershipState::Missing);
        if has_building && !has_missing {
            return Some(MasteryRoadmapTier::PartsBuilding);
        }
        let has_bp = item
            .components
            .iter()
            .any(|c| c.state == ComponentOwnershipState::Blueprint);
        if has_bp && !has_missing {
            return Some(MasteryRoadmapTier::CraftParts);
        }
    }
    if item.market_credit_bp.is_some() && !item.is_prime && item.parts_total == 0 {
        return Some(MasteryRoadmapTier::MarketCreditBp);
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn build_roadmap(
    items: &[MasteryItemEntry],
    catalog_relics: &[CatalogRelic],
    owned_relics: &BTreeMap<String, Vec<(RelicRefinement, usize)>>,
    star_chart: &StarChartProgress,
    intrinsics: &IntrinsicsProgress,
    current_rank: i32,
    total_mr_xp: i64,
    squad_size: usize,
) -> MasteryRoadmapProjection {
    let mut easy = Vec::new();
    let mut relics = Vec::new();
    let mut platinum_priced = Vec::new();
    let mut platinum_unpriced = Vec::new();
    let mut missing_slug_set: BTreeSet<String> = BTreeSet::new();

    // 1. Easy gear ladder.
    for (idx, it) in items.iter().enumerate() {
        if it.status == MasteryStatus::Mastered || it.mastery_xp_remaining <= 0 {
            continue;
        }
        if let Some(tier) = classify_easy_tier(it) {
            let subtitle = match tier {
                MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40 => {
                    format!("Level {}/{}", it.rank, it.max_rank)
                }
                MasteryRoadmapTier::ReadyToGild => "Rank 30 · Visit vendor to Gild".to_owned(),
                MasteryRoadmapTier::MarketCreditBp => {
                    if let Some(cr) = it.market_credit_bp {
                        format!("Market BP · {cr} cr")
                    } else {
                        "Market Credit BP".to_owned()
                    }
                }
                _ => {
                    if it.parts_total > 0 {
                        format!("{}/{} parts held", it.parts_owned, it.parts_total)
                    } else {
                        RoadmapAccessKind::Easy(tier).label().to_owned()
                    }
                }
            };
            easy.push(RoadmapEntry {
                item_index: Some(idx),
                internal_path: it.internal_path.clone(),
                name: it.name.clone(),
                category_label: it.category.label().to_owned(),
                access: RoadmapAccessKind::Easy(tier),
                mastery_xp_remaining: it.mastery_xp_remaining,
                mastery_req: it.mastery_req,
                is_dojo_research: it.is_dojo_research,
                rank: it.rank,
                max_rank: it.max_rank,
                parts_owned: it.parts_owned,
                parts_total: it.parts_total,
                components: it.components.clone(),
                relic_probability: None,
                relevant_relic_count: 0,
                estimated_cost: it.estimated_cost,
                xp_per_platinum: None,
                pinned: it.pinned,
                detail_subtitle: subtitle,
                used_in_recipes: it.used_in_recipes.clone(),
            });
            continue;
        }

        // 2. From Relics (exact joint-distribution DP over owned relics).
        let missing_parts: Vec<&MasteryComponentEntry> = it
            .components
            .iter()
            .filter(|c| c.state == ComponentOwnershipState::Missing)
            .collect();
        if !missing_parts.is_empty() && !owned_relics.is_empty() {
            let mut relic_specs = Vec::new();
            let mut relevant_relic_count = 0usize;
            for relic in catalog_relics {
                let Some(owned_list) = owned_relics.get(relic.relic_path.as_str()) else {
                    continue;
                };
                // Match relic rewards against missing components by internal_path or normalized name.
                let mut matched_slots: Vec<(usize, f64, crate::catalog::RelicReward)> = Vec::new();
                for rw in &relic.rewards {
                    let rw_low = rw.reward_name.to_ascii_lowercase();
                    let found = missing_parts.iter().position(|mp| {
                        rw.reward_internal_path
                            .as_ref()
                            .is_some_and(|rp| rp.as_str() == mp.internal_path.as_str())
                            || rw_low == mp.name.to_ascii_lowercase()
                            || rw_low.trim_end_matches(" blueprint")
                                == mp.name.to_ascii_lowercase().trim_end_matches(" blueprint")
                    });
                    if let Some(part_idx) = found {
                        matched_slots.push((part_idx, rw.chance_intact, rw.clone()));
                    }
                }
                if matched_slots.is_empty() {
                    continue;
                }
                for &(refi, count) in owned_list {
                    if count == 0 {
                        continue;
                    }
                    relevant_relic_count += count;
                    let outcomes = matched_slots
                        .iter()
                        .map(|(part_idx, _, rw)| RelicDropOutcome {
                            part_index: Some(*part_idx),
                            prob_1p: refi.slot_chance(&rw.rarity),
                        })
                        .collect();
                    relic_specs.push(OwnedRelicSpec {
                        count,
                        squad_size,
                        outcomes,
                    });
                }
            }
            if relevant_relic_count > 0 {
                let prob = compute_relic_completion_prob_dp(missing_parts.len(), &relic_specs);
                if prob > 0.0 {
                    relics.push(RoadmapEntry {
                        item_index: Some(idx),
                        internal_path: it.internal_path.clone(),
                        name: it.name.clone(),
                        category_label: it.category.label().to_owned(),
                        access: RoadmapAccessKind::Relics,
                        mastery_xp_remaining: it.mastery_xp_remaining,
                        mastery_req: it.mastery_req,
                        is_dojo_research: it.is_dojo_research,
                        rank: it.rank,
                        max_rank: it.max_rank,
                        parts_owned: it.parts_owned,
                        parts_total: it.parts_total,
                        components: it.components.clone(),
                        relic_probability: Some(prob),
                        relevant_relic_count,
                        estimated_cost: it.estimated_cost,
                        xp_per_platinum: None,
                        pinned: it.pinned,
                        detail_subtitle: format!(
                            "{:.1}% across {} owned relics ({}p)",
                            prob * 100.0,
                            relevant_relic_count,
                            squad_size
                        ),
                        used_in_recipes: it.used_in_recipes.clone(),
                    });
                }
            }
        }

        // 3. With Platinum (strict missing-parts cost, partitioned into priced vs. unpriced).
        if it.tradable {
            if let Some(cost) = it.estimated_cost
                && cost > 0
            {
                let xpp = it.mastery_xp_remaining as f64 / cost as f64;
                platinum_priced.push(RoadmapEntry {
                    item_index: Some(idx),
                    internal_path: it.internal_path.clone(),
                    name: it.name.clone(),
                    category_label: it.category.label().to_owned(),
                    access: RoadmapAccessKind::Platinum,
                    mastery_xp_remaining: it.mastery_xp_remaining,
                    mastery_req: it.mastery_req,
                    is_dojo_research: it.is_dojo_research,
                    rank: it.rank,
                    max_rank: it.max_rank,
                    parts_owned: it.parts_owned,
                    parts_total: it.parts_total,
                    components: it.components.clone(),
                    relic_probability: None,
                    relevant_relic_count: 0,
                    estimated_cost: Some(cost),
                    xp_per_platinum: Some(xpp),
                    pinned: it.pinned,
                    detail_subtitle: format!("{cost}p · {xpp:.0} XP/p"),
                    used_in_recipes: it.used_in_recipes.clone(),
                });
            } else if !it.unpriced_missing_slugs.is_empty() {
                for s in &it.unpriced_missing_slugs {
                    missing_slug_set.insert(s.clone());
                }
                platinum_unpriced.push(RoadmapEntry {
                    item_index: Some(idx),
                    internal_path: it.internal_path.clone(),
                    name: it.name.clone(),
                    category_label: it.category.label().to_owned(),
                    access: RoadmapAccessKind::Platinum,
                    mastery_xp_remaining: it.mastery_xp_remaining,
                    mastery_req: it.mastery_req,
                    is_dojo_research: it.is_dojo_research,
                    rank: it.rank,
                    max_rank: it.max_rank,
                    parts_owned: it.parts_owned,
                    parts_total: it.parts_total,
                    components: it.components.clone(),
                    relic_probability: None,
                    relevant_relic_count: 0,
                    estimated_cost: None,
                    xp_per_platinum: None,
                    pinned: it.pinned,
                    detail_subtitle: "Missing cached prices".to_owned(),
                    used_in_recipes: it.used_in_recipes.clone(),
                });
            }
        }
    }

    // Add remaining Star Chart & Steel Path World Mastery XP (63 XP/node + 1,000 XP/junction).
    if star_chart.has_any() {
        let normal_nodes_missing = star_chart
            .normal
            .total
            .saturating_sub(star_chart.normal.done);
        let normal_junc_missing = star_chart
            .junctions
            .total
            .saturating_sub(star_chart.junctions.done);
        let normal_xp =
            i64::from(normal_nodes_missing) * 63 + i64::from(normal_junc_missing) * 1_000;
        if normal_xp > 0 {
            easy.push(RoadmapEntry {
                item_index: None,
                internal_path: InternalPath::normalize_lossy("/WarMon/World/StarChart"),
                name: "Star Chart".to_owned(),
                category_label: "World".to_owned(),
                access: RoadmapAccessKind::StarChart,
                mastery_xp_remaining: normal_xp,
                mastery_req: 0,
                is_dojo_research: false,
                rank: star_chart.normal.done as i32,
                max_rank: star_chart.normal.total as i32,
                parts_owned: 0,
                parts_total: 0,
                components: Vec::new(),
                relic_probability: None,
                relevant_relic_count: 0,
                estimated_cost: None,
                xp_per_platinum: None,
                pinned: false,
                detail_subtitle: format!(
                    "{}/{} nodes · {}/{} junctions",
                    star_chart.normal.done,
                    star_chart.normal.total,
                    star_chart.junctions.done,
                    star_chart.junctions.total
                ),
                used_in_recipes: Vec::new(),
            });
        }

        let sp_nodes_missing = star_chart
            .steel_path
            .total
            .saturating_sub(star_chart.steel_path.done);
        let sp_junc_missing = star_chart
            .steel_path_junctions
            .total
            .saturating_sub(star_chart.steel_path_junctions.done);
        let sp_xp = i64::from(sp_nodes_missing) * 63 + i64::from(sp_junc_missing) * 1_000;
        if sp_xp > 0 {
            easy.push(RoadmapEntry {
                item_index: None,
                internal_path: InternalPath::normalize_lossy("/WarMon/World/SteelPath"),
                name: "Steel Path".to_owned(),
                category_label: "World".to_owned(),
                access: RoadmapAccessKind::StarChart,
                mastery_xp_remaining: sp_xp,
                mastery_req: 0,
                is_dojo_research: false,
                rank: star_chart.steel_path.done as i32,
                max_rank: star_chart.steel_path.total as i32,
                parts_owned: 0,
                parts_total: 0,
                components: Vec::new(),
                relic_probability: None,
                relevant_relic_count: 0,
                estimated_cost: None,
                xp_per_platinum: None,
                pinned: false,
                detail_subtitle: format!(
                    "{}/{} nodes · {}/{} junctions",
                    star_chart.steel_path.done,
                    star_chart.steel_path.total,
                    star_chart.steel_path_junctions.done,
                    star_chart.steel_path_junctions.total
                ),
                used_in_recipes: Vec::new(),
            });
        }
    }

    // Add missing Railjack & Duviri Intrinsics to Easy (AlecaFrame-style, +1,500 XP per rank).
    if intrinsics.railjack.total > intrinsics.railjack.done {
        let missing = intrinsics.railjack.total - intrinsics.railjack.done;
        let xp = i64::from(missing) * 1_500;
        easy.push(RoadmapEntry {
            item_index: None,
            internal_path: InternalPath::normalize_lossy("/WarMon/Intrinsics/Railjack"),
            name: "Railjack Intrinsics".to_owned(),
            category_label: "Intrinsics".to_owned(),
            access: RoadmapAccessKind::Intrinsic,
            mastery_xp_remaining: xp,
            mastery_req: 0,
            is_dojo_research: false,
            rank: intrinsics.railjack.done as i32,
            max_rank: intrinsics.railjack.total as i32,
            parts_owned: 0,
            parts_total: 0,
            components: Vec::new(),
            relic_probability: None,
            relevant_relic_count: 0,
            estimated_cost: None,
            xp_per_platinum: None,
            pinned: false,
            detail_subtitle: format!(
                "{}/{} ranks ({missing} remaining · 1,500 XP each)",
                intrinsics.railjack.done, intrinsics.railjack.total
            ),
            used_in_recipes: Vec::new(),
        });
    }
    if intrinsics.drifter.total > intrinsics.drifter.done {
        let missing = intrinsics.drifter.total - intrinsics.drifter.done;
        let xp = i64::from(missing) * 1_500;
        easy.push(RoadmapEntry {
            item_index: None,
            internal_path: InternalPath::normalize_lossy("/WarMon/Intrinsics/Drifter"),
            name: "Duviri Intrinsics".to_owned(),
            category_label: "Intrinsics".to_owned(),
            access: RoadmapAccessKind::Intrinsic,
            mastery_xp_remaining: xp,
            mastery_req: 0,
            is_dojo_research: false,
            rank: intrinsics.drifter.done as i32,
            max_rank: intrinsics.drifter.total as i32,
            parts_owned: 0,
            parts_total: 0,
            components: Vec::new(),
            relic_probability: None,
            relevant_relic_count: 0,
            estimated_cost: None,
            xp_per_platinum: None,
            pinned: false,
            detail_subtitle: format!(
                "{}/{} ranks ({missing} remaining · 1,500 XP each)",
                intrinsics.drifter.done, intrinsics.drifter.total
            ),
            used_in_recipes: Vec::new(),
        });
    }

    // Sort each Roadmap list by its canonical recommended order.
    easy.sort_by(|a, b| {
        let rank_key = |acc: RoadmapAccessKind| -> u8 {
            match acc {
                RoadmapAccessKind::Easy(t) => t as u8,
                RoadmapAccessKind::StarChart => 8,
                RoadmapAccessKind::Intrinsic => 9,
                _ => 10,
            }
        };
        rank_key(a.access)
            .cmp(&rank_key(b.access))
            .then_with(|| b.mastery_xp_remaining.cmp(&a.mastery_xp_remaining))
            .then_with(|| a.name.cmp(&b.name))
    });

    relics.sort_by(|a, b| {
        b.relic_probability
            .unwrap_or(0.0)
            .total_cmp(&a.relic_probability.unwrap_or(0.0))
            .then_with(|| b.mastery_xp_remaining.cmp(&a.mastery_xp_remaining))
            .then_with(|| a.name.cmp(&b.name))
    });

    platinum_priced.sort_by(|a, b| {
        b.xp_per_platinum
            .unwrap_or(0.0)
            .total_cmp(&a.xp_per_platinum.unwrap_or(0.0))
            .then_with(|| {
                a.estimated_cost
                    .unwrap_or(i64::MAX)
                    .cmp(&b.estimated_cost.unwrap_or(i64::MAX))
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    platinum_unpriced.sort_by(|a, b| {
        b.mastery_xp_remaining
            .cmp(&a.mastery_xp_remaining)
            .then_with(|| a.name.cmp(&b.name))
    });

    let easy_xp: i64 = easy.iter().map(|e| e.mastery_xp_remaining).sum();
    let easy_potential_rank = if easy_xp > 0 {
        let (r, _, _) = mastery_rank_from_xp(total_mr_xp + easy_xp);
        if r > current_rank { Some(r) } else { None }
    } else {
        None
    };
    let relic_xp: i64 = relics.iter().map(|e| e.mastery_xp_remaining).sum();
    let buyable_xp: i64 = platinum_priced.iter().map(|e| e.mastery_xp_remaining).sum();
    let best = platinum_priced.first();

    MasteryRoadmapProjection {
        easy_xp,
        easy_potential_rank,
        relic_xp,
        buyable_xp,
        best_value_name: best.map(|b| b.name.clone()),
        best_value_xp_per_plat: best.and_then(|b| b.xp_per_platinum),
        best_value_cost: best.and_then(|b| b.estimated_cost),
        easy,
        relics,
        platinum_priced,
        platinum_unpriced,
        missing_price_slugs: missing_slug_set.into_iter().collect(),
    }
}

fn build_mastery_plan(
    items: &[MasteryItemEntry],
    items_by_path: &HashMap<&str, &CatalogItem>,
    recipe_by_result: &HashMap<&str, &CatalogRecipe>,
    owned_pool: &BTreeMap<InternalPath, i64>,
    owned_credits: i64,
    pins: &BTreeSet<String>,
    keep_mastered: &BTreeSet<String>,
) -> MasteryPlanProjection {
    if pins.is_empty() {
        return MasteryPlanProjection {
            owned_credits,
            ..Default::default()
        };
    }

    let item_index_by_path: HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .map(|(i, it)| (it.internal_path.as_str(), i))
        .collect();

    let mut planned_items = Vec::new();
    let mut newly_mastered_pins = Vec::new();
    let mut total_material_needed: BTreeMap<InternalPath, (String, i64)> = BTreeMap::new();
    let mut total_credits = 0i64;
    let mut total_xp = 0i64;
    let mut craftable_count = 0usize;

    for pin_path in pins {
        let item_idx = item_index_by_path.get(pin_path.as_str()).copied();
        let entry = item_idx.and_then(|i| items.get(i));
        let name = entry
            .map(|e| e.name.clone())
            .or_else(|| {
                items_by_path
                    .get(pin_path.as_str())
                    .map(|c| c.name_en.clone())
            })
            .unwrap_or_else(|| humanize_path_tail(pin_path));

        if let Some(e) = entry
            && e.status == MasteryStatus::Mastered
            && !keep_mastered.contains(pin_path)
        {
            newly_mastered_pins.push((pin_path.clone(), name.clone()));
        }

        let xp_rem = entry.map_or(0, |e| e.mastery_xp_remaining);
        total_xp += xp_rem;

        let recipe = recipe_by_result.get(pin_path.as_str()).copied();
        let mut item_credits = 0i64;
        let mut missing_resources = Vec::new();
        let mut item_needed_rows = 0usize;
        let mut item_satisfied_rows = 0usize;

        if let Some(r) = recipe {
            item_credits += r.build_price.unwrap_or(0).max(0);
            for ing in &r.ingredients {
                let ing_path = ing.ingredient_path.as_str();
                let owned = owned_pool.get(&ing.ingredient_path).copied().unwrap_or(0);
                let needed = ing.count.max(1);
                item_needed_rows += 1;
                if owned >= needed {
                    item_satisfied_rows += 1;
                }
                let mat_name = items_by_path
                    .get(ing_path)
                    .map_or_else(|| humanize_path_tail(ing_path), |ci| ci.name_en.clone());

                // Recursively roll up sub-recipe resources when the sub-part is not yet built.
                if owned < needed
                    && let Some(sub_r) = recipe_by_result.get(ing_path).copied()
                {
                    let sub_crafts = (needed - owned).max(1);
                    item_credits += sub_r.build_price.unwrap_or(0).max(0) * sub_crafts;
                    for sub_ing in &sub_r.ingredients {
                        let sn = sub_ing.count.max(1) * sub_crafts;
                        let so = owned_pool
                            .get(&sub_ing.ingredient_path)
                            .copied()
                            .unwrap_or(0);
                        let sub_name = items_by_path
                            .get(sub_ing.ingredient_path.as_str())
                            .map_or_else(
                                || humanize_path_tail(sub_ing.ingredient_path.as_str()),
                                |ci| ci.name_en.clone(),
                            );
                        let agg = total_material_needed
                            .entry(sub_ing.ingredient_path.clone())
                            .or_insert_with(|| (sub_name.clone(), 0));
                        agg.1 += sn;
                        if so < sn {
                            missing_resources.push(CombinedMaterialRow {
                                internal_path: sub_ing.ingredient_path.clone(),
                                name: sub_name,
                                owned: so,
                                needed: sn,
                                missing: (sn - so).max(0),
                                is_credits: false,
                            });
                        }
                    }
                } else {
                    let agg = total_material_needed
                        .entry(ing.ingredient_path.clone())
                        .or_insert_with(|| (mat_name.clone(), 0));
                    agg.1 += needed;
                    if owned < needed {
                        missing_resources.push(CombinedMaterialRow {
                            internal_path: ing.ingredient_path.clone(),
                            name: mat_name,
                            owned,
                            needed,
                            missing: (needed - owned).max(0),
                            is_credits: false,
                        });
                    }
                }
            }
        }

        total_credits += item_credits;
        let has_recipe = recipe.is_some();
        let craftable_now = has_recipe
            && (entry.is_some_and(|e| {
                matches!(
                    e.foundry_status,
                    Some(FoundryStatus::ReadyDirect | FoundryStatus::Claimable)
                )
            }) || (item_needed_rows > 0 && item_satisfied_rows == item_needed_rows));
        if craftable_now {
            craftable_count += 1;
        }
        let completeness = if !has_recipe {
            0.0
        } else if craftable_now {
            1.0
        } else if item_needed_rows == 0 {
            0.0
        } else {
            item_satisfied_rows as f32 / item_needed_rows as f32
        };

        planned_items.push(PlannedMasteryItem {
            item_index: item_idx,
            internal_path: InternalPath::normalize_lossy(pin_path),
            name,
            mastery_xp_remaining: xp_rem,
            has_recipe,
            craftable_now,
            completeness,
            credits: item_credits,
            components: entry.map_or_else(Vec::new, |e| e.components.clone()),
            missing_resources,
        });
    }

    let mut materials: Vec<CombinedMaterialRow> = total_material_needed
        .into_iter()
        .map(|(path, (name, needed))| {
            let owned = owned_pool.get(&path).copied().unwrap_or(0);
            CombinedMaterialRow {
                internal_path: path,
                name,
                owned,
                needed,
                missing: (needed - owned).max(0),
                is_credits: false,
            }
        })
        .collect();
    if total_credits > 0 {
        materials.push(CombinedMaterialRow {
            internal_path: InternalPath::normalize_lossy("/WarMon/Currency/Credits"),
            name: "Credits".to_owned(),
            owned: owned_credits,
            needed: total_credits,
            missing: (total_credits - owned_credits).max(0),
            is_credits: true,
        });
    }
    materials.sort_by(|a, b| {
        (b.missing > 0)
            .cmp(&(a.missing > 0))
            .then_with(|| {
                let ra = a.missing as f64 / a.needed.max(1) as f64;
                let rb = b.missing as f64 / b.needed.max(1) as f64;
                rb.total_cmp(&ra)
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    MasteryPlanProjection {
        items: planned_items,
        craftable_count,
        total_xp,
        total_credits,
        owned_credits,
        materials,
        newly_mastered_pins,
    }
}

fn build_codex_entries(profile: Option<&PersonalProfileSummary>) -> Vec<CodexEntryView> {
    let Some(prof) = profile else {
        return Vec::new();
    };
    let mut rows: Vec<CodexEntryView> = prof
        .codex_scans
        .iter()
        .map(|s| {
            let required = codex_required_scans(&s.internal_path);
            let complete = required.map(|req| s.scans >= req);
            CodexEntryView {
                internal_path: s.internal_path.clone(),
                name: humanize_path_tail(&s.internal_path),
                faction: codex_faction_for_path(&s.internal_path),
                scans: s.scans,
                required,
                complete,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

fn build_incarnon_entries(
    catalog_items: &[CatalogItem],
    catalog_recipes: &[CatalogRecipe],
    owned_equipment_paths: &HashSet<String>,
    owned_pool: &BTreeMap<InternalPath, i64>,
    incarnon_state: &IncarnonInventoryState,
    live_circuit_incarnons: &[String],
) -> Vec<IncarnonEntryView> {
    // Index catalog weapons, Incarnon Genesis adapters, and owned status by base family.
    let mut catalog_by_family: HashMap<String, (&CatalogItem, &'static str)> = HashMap::new();
    let mut adapter_by_family: HashMap<String, &CatalogItem> = HashMap::new();
    let mut owned_families: HashSet<String> = HashSet::new();
    let mut evolution_by_family: HashMap<String, u8> = HashMap::new();
    let mut adapter_count_by_family: HashMap<String, i64> = HashMap::new();

    for it in catalog_items {
        if it.internal_path.as_str().contains("/IncarnonAdapters/")
            || it
                .name_en
                .to_ascii_lowercase()
                .ends_with(" incarnon genesis")
        {
            let fam = incarnon_weapon_family(&it.name_en);
            adapter_by_family
                .entry(fam)
                .and_modify(|cur| {
                    if cur.texture_path.is_none() && it.texture_path.is_some() {
                        *cur = it;
                    }
                })
                .or_insert(it);
            continue;
        }
        let slot = match it.category.as_str() {
            "Primary" => "Primary",
            "Secondary" => "Secondary",
            "Melee" | "Weapon" => "Melee",
            _ => continue,
        };
        let fam = incarnon_weapon_family(&it.name_en);
        // Prefer exact base name over Prime/Vandal/Wraith as representative catalog item.
        catalog_by_family
            .entry(fam.clone())
            .and_modify(|cur| {
                if it.name_en.eq_ignore_ascii_case(&fam) {
                    *cur = (it, slot);
                }
            })
            .or_insert((it, slot));

        if owned_equipment_paths.contains(it.internal_path.as_str()) {
            owned_families.insert(fam.clone());
        }
        if let Some(&evo) = incarnon_state.evolutions.get(it.internal_path.as_str()) {
            let e = evolution_by_family.entry(fam).or_insert(0);
            if evo > *e {
                *e = evo;
            }
        }
    }

    // Match spare Genesis adapters by item name or internal path leaf.
    for (adapter_path, &count) in &incarnon_state.spare_adapters {
        if count <= 0 {
            continue;
        }
        let leaf = humanize_path_tail(adapter_path);
        let fam = incarnon_weapon_family(&leaf);
        *adapter_count_by_family.entry(fam).or_insert(0) += count;
    }

    let mut bp_result_owned: HashSet<String> = HashSet::new();
    for r in catalog_recipes {
        if owned_pool.get(&r.recipe_path).copied().unwrap_or(0) > 0 {
            bp_result_owned.insert(r.result_path.as_str().to_owned());
        }
    }

    let current_week = match_circuit_incarnon_week(live_circuit_incarnons);
    let total_weeks = CIRCUIT_INCARNON_ROTATION.len();

    let mut out = Vec::new();

    // 1. Genesis adapters across the 9-week Steel Path Circuit rotation.
    for (week_idx, week) in CIRCUIT_INCARNON_ROTATION.iter().enumerate() {
        let weeks_away = current_week.map(|cur| (week_idx + total_weeks - cur) % total_weeks);
        for &weapon_name in *week {
            let fam = incarnon_weapon_family(weapon_name);
            let (cat_item, slot) = catalog_by_family
                .get(&fam)
                .map_or((None, "Primary"), |&(ci, s)| (Some(ci), s));
            let adapter_item = adapter_by_family.get(&fam).copied();
            let weapon_owned = owned_families.contains(&fam);
            let evolution = evolution_by_family.get(&fam).copied();
            let adapter_count = adapter_count_by_family.get(&fam).copied().unwrap_or(0);
            let status = if evolution.is_some() {
                IncarnonStatus::Unlocked
            } else if adapter_count > 0 {
                IncarnonStatus::AdapterOwned
            } else {
                IncarnonStatus::Missing
            };
            out.push(IncarnonEntryView {
                kind: IncarnonKind::Genesis,
                name: weapon_name.to_owned(),
                slot,
                internal_path: cat_item.map(|c| c.internal_path.clone()),
                icon_path: adapter_item.or(cat_item).map(|c| c.internal_path.clone()),
                status,
                weapon_owned,
                blueprint_owned: false,
                adapter_count,
                evolution,
                circuit_weeks: weeks_away,
            });
        }
    }

    // 2. Native Incarnon weapons (Zariman & Sanctum Anatomica).
    for &(weapon_name, slot) in NATIVE_INCARNON_WEAPONS {
        let fam = incarnon_weapon_family(weapon_name);
        let cat_item = catalog_by_family.get(&fam).map(|&(ci, _)| ci);
        let weapon_owned = owned_families.contains(&fam);
        let evolution = evolution_by_family.get(&fam).copied();
        let blueprint_owned =
            cat_item.is_some_and(|ci| bp_result_owned.contains(ci.internal_path.as_str()));
        let status = if weapon_owned || evolution.is_some() {
            IncarnonStatus::Unlocked
        } else {
            IncarnonStatus::Missing
        };
        out.push(IncarnonEntryView {
            kind: IncarnonKind::Native,
            name: weapon_name.to_owned(),
            slot,
            internal_path: cat_item.map(|c| c.internal_path.clone()),
            icon_path: cat_item.map(|c| c.internal_path.clone()),
            status,
            weapon_owned,
            blueprint_owned,
            adapter_count: 0,
            evolution,
            circuit_weeks: None,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{RecipeIngredient, RelicReward};
    use proptest::prelude::*;
    use serde_json::json;

    fn mk_item(
        path: &str,
        name: &str,
        cat: &str,
        tradable: bool,
        max_rank: Option<i32>,
    ) -> CatalogItem {
        CatalogItem {
            internal_path: InternalPath::normalize_lossy(path),
            category: cat.to_owned(),
            name_en: name.to_owned(),
            localized_names: BTreeMap::new(),
            mastery_req: Some(8),
            tradable,
            vaulted: false,
            ducats: None,
            max_rank,
            texture_path: None,
            extra: json!({}),
        }
    }

    #[test]
    fn rank40_partial_mastery_and_ungilded_modular_classification() {
        let kuva_bramma = mk_item(
            "/Lotus/Weapons/Grineer/Bows/KuvaLich/KuvaBramma",
            "Kuva Bramma",
            "Primary",
            false,
            Some(40),
        );
        let amp = mk_item(
            "/Lotus/Weapons/Sentients/OperatorAmplifiers/Set1/Barrel/SentAmpSet1BarrelPartA",
            "Raplak Prism",
            "Secondary",
            false,
            Some(30),
        );
        let excal_prime = mk_item(
            "/Lotus/Powersuits/Excalibur/ExcaliburPrime",
            "Excalibur Prime",
            "Warframe",
            false,
            Some(30),
        );
        let items = vec![kuva_bramma.clone(), amp.clone(), excal_prime];
        let holdings = vec![InventoryHolding {
            internal_path: amp.internal_path.clone(),
            item_oid: "1".into(),
            category: "Amp".into(),
            mod_rank: -1,
            subtype: String::new(),
            quantity: 1,
            xp: Some(450_000),
            forma_count: Some(0),
            polarized: Some(0),
            equipped: false,
            extra: Value::Null,
        }];
        // Kuva Bramma leveled to Rank 30 (450,000 affinity -> 30/40, 1,000 MR XP remaining).
        let xp_records = vec![MasteryXpRecord {
            internal_path: kuva_bramma.internal_path.clone(),
            xp: 450_000,
            mastered: true, // raw flag from old 450k threshold must NOT mark Rank-40 mastered!
            helminth_subsumed: false,
            gilded: false,
        }];
        let extras = InventoryMasteryExtras::default();
        let pins = BTreeSet::new();
        let keep = BTreeSet::new();
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &items,
            catalog_recipes: &[],
            catalog_relics: &[],
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &xp_records,
            owned_credits: 0,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &pins,
            mastery_plan_keep_mastered: &keep,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        // Excalibur Prime hidden when hide_founder = true and unowned.
        assert_eq!(proj.items.len(), 2);

        let bramma = proj
            .items
            .iter()
            .find(|i| i.name == "Kuva Bramma")
            .expect("Kuva Bramma present");
        assert_eq!(bramma.status, MasteryStatus::PartiallyMastered);
        assert_eq!(bramma.rank, 30);
        assert_eq!(bramma.max_rank, 40);
        assert_eq!(bramma.mastery_xp_earned, 3_000);
        assert_eq!(bramma.mastery_xp_remaining, 1_000);

        let prism = proj
            .items
            .iter()
            .find(|i| i.name == "Raplak Prism")
            .expect("Raplak Prism present");
        assert_eq!(prism.status, MasteryStatus::Ungilded);
        assert_eq!(prism.mastery_xp_earned, 0);
        assert_eq!(prism.mastery_xp_remaining, 3_000);

        // Roadmap Easy puts Kuva Bramma in Tier 0 and Raplak Prism in Tier 1 (Ready to Gild).
        assert_eq!(proj.roadmap.easy.len(), 2);
        assert_eq!(
            proj.roadmap.easy[0].access,
            RoadmapAccessKind::Easy(MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40)
        );
        assert_eq!(
            proj.roadmap.easy[1].access,
            RoadmapAccessKind::Easy(MasteryRoadmapTier::ReadyToGild)
        );
    }

    #[test]
    fn strict_platinum_pricing_never_quotes_partial_missing_parts() {
        let mut prime = mk_item(
            "/Lotus/Weapons/Tenno/Rifle/BratonPrime",
            "Braton Prime",
            "Primary",
            true,
            Some(30),
        );
        prime.extra = json!({ "wfm_slug": "braton_prime_set" });
        let mut barrel = mk_item(
            "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeBarrel",
            "Braton Prime Barrel",
            "PrimePart",
            true,
            None,
        );
        barrel.extra = json!({ "wfm_slug": "braton_prime_barrel" });
        let mut stock = mk_item(
            "/Lotus/Types/Recipes/Weapons/WeaponParts/BratonPrimeStock",
            "Braton Prime Stock",
            "PrimePart",
            true,
            None,
        );
        stock.extra = json!({ "wfm_slug": "braton_prime_stock" });

        let recipe = CatalogRecipe {
            recipe_path: InternalPath::normalize_lossy(
                "/Lotus/Types/Recipes/Weapons/BratonPrimeBlueprint",
            ),
            result_path: prime.internal_path.clone(),
            result_count: 1,
            build_time_sec: Some(43_200),
            build_price: Some(15_000),
            ingredients: vec![
                RecipeIngredient {
                    ingredient_path: barrel.internal_path.clone(),
                    count: 1,
                },
                RecipeIngredient {
                    ingredient_path: stock.internal_path.clone(),
                    count: 1,
                },
            ],
            extra: Value::Null,
        };
        // Player already owns the Blueprint, missing Barrel & Stock.
        let holdings = vec![InventoryHolding {
            internal_path: recipe.recipe_path.clone(),
            item_oid: String::new(),
            category: "Blueprint".into(),
            mod_rank: -1,
            subtype: String::new(),
            quantity: 1,
            xp: None,
            forma_count: None,
            polarized: None,
            equipped: false,
            extra: Value::Null,
        }];
        let items = vec![prime, barrel, stock];
        let recipes = vec![recipe];
        let extras = InventoryMasteryExtras::default();
        let pins = BTreeSet::new();
        let keep = BTreeSet::new();

        // Only Barrel + Full Set are priced; Stock is missing a price -> MUST be unpriced!
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &items,
            catalog_recipes: &recipes,
            catalog_relics: &[],
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 0,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |slug| match slug {
                "braton_prime_set" => Some(25),
                "braton_prime_barrel" => Some(5),
                _ => None,
            },
            mastery_plan_pins: &pins,
            mastery_plan_keep_mastered: &keep,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        assert_eq!(proj.roadmap.platinum_priced.len(), 0);
        assert_eq!(proj.roadmap.platinum_unpriced.len(), 1);
        assert!(
            proj.roadmap
                .missing_price_slugs
                .contains(&"braton_prime_stock".to_owned())
        );

        // Once Stock is also priced (8p), total missing parts = 5 + 8 = 13p < 25p set price -> 13p!
        let proj2 = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &items,
            catalog_recipes: &recipes,
            catalog_relics: &[],
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 0,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |slug| match slug {
                "braton_prime_set" => Some(25),
                "braton_prime_barrel" => Some(5),
                "braton_prime_stock" => Some(8),
                _ => None,
            },
            mastery_plan_pins: &pins,
            mastery_plan_keep_mastered: &keep,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });
        assert_eq!(proj2.roadmap.platinum_priced.len(), 1);
        assert_eq!(proj2.roadmap.platinum_priced[0].estimated_cost, Some(13));
    }

    #[test]
    fn roadmap_relic_dp_and_intrinsics_and_plan_combined_materials() {
        let prime = mk_item(
            "/Lotus/Weapons/Tenno/Rifle/ParisPrime",
            "Paris Prime",
            "Primary",
            true,
            Some(30),
        );
        let limb = mk_item(
            "/Lotus/Types/Recipes/Weapons/WeaponParts/ParisPrimeLowerLimb",
            "Paris Prime Lower Limb",
            "PrimePart",
            true,
            None,
        );
        let alloy = mk_item(
            "/Lotus/Types/Items/MiscItems/AlloyPlate",
            "Alloy Plate",
            "Resource",
            false,
            None,
        );
        let recipe = CatalogRecipe {
            recipe_path: InternalPath::normalize_lossy(
                "/Lotus/Types/Recipes/Weapons/ParisPrimeBlueprint",
            ),
            result_path: prime.internal_path.clone(),
            result_count: 1,
            build_time_sec: Some(43_200),
            build_price: Some(15_000),
            ingredients: vec![
                RecipeIngredient {
                    ingredient_path: limb.internal_path.clone(),
                    count: 1,
                },
                RecipeIngredient {
                    ingredient_path: alloy.internal_path.clone(),
                    count: 500,
                },
            ],
            extra: Value::Null,
        };
        let relic = CatalogRelic {
            relic_path: InternalPath::normalize_lossy(
                "/Lotus/Types/Game/Projections/T1VoidProjectionP1",
            ),
            tier: "Lith".into(),
            code: "P1".into(),
            name_en: "Lith P1 Relic".into(),
            market_slug: None,
            vaulted: false,
            rewards: vec![RelicReward {
                reward_name: "Paris Prime Lower Limb".into(),
                reward_internal_path: Some(limb.internal_path.clone()),
                reward_market_slug: None,
                rarity: "common".into(),
                chance_intact: 0.2533,
                ducats: Some(15),
            }],
        };
        let holdings = vec![
            InventoryHolding {
                internal_path: recipe.recipe_path.clone(),
                item_oid: String::new(),
                category: "Blueprint".into(),
                mod_rank: -1,
                subtype: String::new(),
                quantity: 1,
                xp: None,
                forma_count: None,
                polarized: None,
                equipped: false,
                extra: Value::Null,
            },
            InventoryHolding {
                internal_path: relic.relic_path.clone(),
                item_oid: String::new(),
                category: "Relic".into(),
                mod_rank: -1,
                subtype: "intact".into(),
                quantity: 4,
                xp: None,
                forma_count: None,
                polarized: None,
                equipped: false,
                extra: Value::Null,
            },
            InventoryHolding {
                internal_path: alloy.internal_path.clone(),
                item_oid: String::new(),
                category: "Resource".into(),
                mod_rank: -1,
                subtype: String::new(),
                quantity: 200,
                xp: None,
                forma_count: None,
                polarized: None,
                equipped: false,
                extra: Value::Null,
            },
        ];
        let extras = InventoryMasteryExtras {
            intrinsics: Some(IntrinsicsProgress {
                railjack: ProgressPair {
                    done: 40,
                    total: 50,
                },
                drifter: ProgressPair {
                    done: 40,
                    total: 40,
                },
            }),
            ..Default::default()
        };
        let mut pins = BTreeSet::new();
        pins.insert(prime.internal_path.as_str().to_owned());
        let keep = BTreeSet::new();

        let proj_1p = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &[prime.clone(), limb.clone(), alloy.clone()],
            catalog_recipes: std::slice::from_ref(&recipe),
            catalog_relics: std::slice::from_ref(&relic),
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 5_000,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &pins,
            mastery_plan_keep_mastered: &keep,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        // Railjack Intrinsics missing 10 ranks -> +15,000 XP in Easy.
        assert_eq!(proj_1p.roadmap.easy.len(), 1);
        assert_eq!(proj_1p.roadmap.easy[0].access, RoadmapAccessKind::Intrinsic);
        assert_eq!(proj_1p.roadmap.easy[0].mastery_xp_remaining, 15_000);

        // From Relics has Paris Prime with 4 owned relics.
        assert_eq!(proj_1p.roadmap.relics.len(), 1);
        let p1 = proj_1p.roadmap.relics[0]
            .relic_probability
            .expect("1p relic prob");
        assert!(p1 > 0.65 && p1 < 0.75);

        // 4p squad odds must exceed 1p solo odds.
        let proj_4p = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &[prime.clone(), limb.clone(), alloy.clone()],
            catalog_recipes: std::slice::from_ref(&recipe),
            catalog_relics: std::slice::from_ref(&relic),
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 5_000,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &pins,
            mastery_plan_keep_mastered: &keep,
            hide_founder: true,
            squad_size: 4,
            now_ms: 1_000,
        });
        let p4 = proj_4p.roadmap.relics[0]
            .relic_probability
            .expect("4p relic prob");
        assert!(p4 > p1);

        // Mastery Plan combined materials reports Alloy Plate shortfall (200/500) + Credits (5,000/15,000).
        assert_eq!(proj_1p.plan.items.len(), 1);
        assert_eq!(proj_1p.plan.total_credits, 15_000);
        let alloy_row = proj_1p
            .plan
            .materials
            .iter()
            .find(|m| m.name == "Alloy Plate")
            .expect("Alloy Plate row");
        assert_eq!(alloy_row.owned, 200);
        assert_eq!(alloy_row.needed, 500);
        assert_eq!(alloy_row.missing, 300);
        assert!(
            proj_1p
                .needed_reward_paths
                .contains(limb.internal_path.as_str())
        );
    }

    #[test]
    fn parse_personal_profile_extracts_mr_star_chart_intrinsics_and_codex() {
        let payload = json!({
            "Results": [{
                "DisplayName": "TennoOne\u{e000}",
                "PlayerLevel": 24,
                "Missions": [
                    { "Tag": "SolNode1", "Completes": 3, "Tier": 1 },
                    { "Tag": "SolNode2", "Completes": 1 },
                    { "Tag": "VenusToMercuryJunction", "Completes": 1, "Tier": 1 }
                ],
                "PlayerSkills": {
                    "LPS_TACTICAL": 10,
                    "LPS_PILOTING": 8,
                    "LPS_DRIFT_RIDING": 9
                }
            }],
            "Stats": {
                "Scans": [
                    { "type": "/Lotus/Types/Enemies/Grineer/GrineerLancer", "scans": 25 },
                    { "type": "/Lotus/Types/Enemies/Corpus/UnknownSpecialUnit", "scans": 2 }
                ]
            }
        });
        let bytes = serde_json::to_vec(&payload).expect("serialize profile");
        let prof =
            parse_personal_profile_json("abcdef0123456789abcdef01", &bytes, 9_999).expect("parse");
        assert_eq!(prof.display_name.as_deref(), Some("TennoOne"));
        assert_eq!(prof.mastery_rank, Some(24));
        assert_eq!(prof.star_chart.normal.done, 2);
        assert_eq!(prof.star_chart.steel_path.done, 1);
        assert_eq!(prof.star_chart.junctions.done, 1);
        assert_eq!(prof.star_chart.steel_path_junctions.done, 1);
        assert_eq!(prof.intrinsics.railjack.done, 18);
        assert_eq!(prof.intrinsics.drifter.done, 9);
        assert_eq!(prof.codex_scans.len(), 2);
    }

    #[test]
    fn used_in_recipes_flags_crafting_ingredient_traps() {
        let boltor = mk_item(
            "/Lotus/Weapons/Tenno/Rifle/Boltor",
            "Boltor",
            "Primary",
            false,
            Some(30),
        );
        let kronen = mk_item(
            "/Lotus/Weapons/Tenno/Melee/Tonfa/Kronen",
            "Kronen",
            "Melee",
            false,
            Some(30),
        );
        let boltace = mk_item(
            "/Lotus/Weapons/Tenno/Melee/Tonfa/Boltace",
            "Boltace",
            "Melee",
            false,
            Some(30),
        );
        let boltace_recipe = CatalogRecipe {
            recipe_path: InternalPath::normalize_lossy(
                "/Lotus/Types/Recipes/Weapons/BoltaceBlueprint",
            ),
            result_path: boltace.internal_path.clone(),
            result_count: 1,
            build_price: Some(25_000),
            build_time_sec: Some(43_200),
            ingredients: vec![
                RecipeIngredient {
                    ingredient_path: boltor.internal_path.clone(),
                    count: 1,
                },
                RecipeIngredient {
                    ingredient_path: kronen.internal_path.clone(),
                    count: 1,
                },
            ],
            extra: Value::Null,
        };
        let holdings = vec![InventoryHolding {
            internal_path: boltor.internal_path.clone(),
            item_oid: String::new(),
            category: "Primary".into(),
            mod_rank: -1,
            subtype: String::new(),
            quantity: 1,
            xp: Some(100_000),
            forma_count: None,
            polarized: None,
            equipped: false,
            extra: Value::Null,
        }];
        let empty = BTreeSet::new();
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &[boltor.clone(), kronen, boltace],
            catalog_recipes: std::slice::from_ref(&boltace_recipe),
            catalog_relics: &[],
            holdings: &holdings,
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 50_000,
            personal_profile: None,
            inventory_extras: &InventoryMasteryExtras::default(),
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &empty,
            mastery_plan_keep_mastered: &empty,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        let boltor_item = proj
            .items
            .iter()
            .find(|i| i.name == "Boltor")
            .expect("Boltor item");
        assert_eq!(boltor_item.used_in_recipes, vec!["Boltace".to_owned()]);
        let boltor_roadmap = proj
            .roadmap
            .easy
            .iter()
            .find(|r| r.name == "Boltor")
            .expect("Boltor roadmap row");
        assert_eq!(boltor_roadmap.used_in_recipes, vec!["Boltace".to_owned()]);
    }

    #[test]
    fn classify_rejects_non_mastery_resources_exalted_and_modular_subparts() {
        let egg_hatcher = mk_item(
            "/Lotus/Types/Game/KubrowPet/EggHatcher",
            "Incubator Power Core",
            "Resource",
            false,
            None,
        );
        assert_eq!(classify_mastery_category(&egg_hatcher), None);

        let exalted = mk_item(
            "/Lotus/Powersuits/Excalibur/DoomSword",
            "Exalted Blade",
            "Weapon",
            false,
            Some(30),
        );
        assert_eq!(classify_mastery_category(&exalted), None);

        let zaw_grip = mk_item(
            "/Lotus/Weapons/Ostron/Melee/ModularMelee01/Handle/HandleOne",
            "Peye",
            "Secondary",
            false,
            None,
        );
        assert_eq!(classify_mastery_category(&zaw_grip), None);

        let zaw_strike = mk_item(
            "/Lotus/Weapons/Ostron/Melee/ModularMelee01/Tip/TipOne",
            "Balla",
            "Secondary",
            false,
            None,
        );
        assert_eq!(
            classify_mastery_category(&zaw_strike),
            Some(MasteryCategory::Melee)
        );

        let plague_kripath = mk_item(
            "/Lotus/Weapons/Ostron/Melee/ModularMeleeInfested/Tips/InfestedTipOne",
            "Plague Kripath",
            "Melee",
            false,
            None,
        );
        assert_eq!(
            classify_mastery_category(&plague_kripath),
            Some(MasteryCategory::Melee)
        );

        let plague_keewar = mk_item(
            "/Lotus/Weapons/Ostron/Melee/ModularMeleeInfested/Tips/InfestedTipTwo",
            "Plague Keewar",
            "Melee",
            false,
            None,
        );
        assert_eq!(
            classify_mastery_category(&plague_keewar),
            Some(MasteryCategory::Melee)
        );

        let plague_grip = mk_item(
            "/Lotus/Weapons/Ostron/Melee/ModularMeleeInfested/Handles/InfestedHandleOne",
            "Plague Akwin",
            "Melee",
            false,
            None,
        );
        assert_eq!(classify_mastery_category(&plague_grip), None);

        let sentinel_gun = mk_item(
            "/Lotus/Types/Sentinels/SentinelWeapons/BurstLaserPistol",
            "Burst Laser",
            "Weapon",
            false,
            Some(30),
        );
        assert_eq!(
            classify_mastery_category(&sentinel_gun),
            Some(MasteryCategory::Companions)
        );
        assert!(!is_6k_mastery_item(
            sentinel_gun.internal_path.as_str(),
            MasteryCategory::Companions
        ));
    }

    #[test]
    fn roadmap_emits_star_chart_and_steel_path_world_mr_entries() {
        let extras = InventoryMasteryExtras {
            star_chart: Some(StarChartProgress {
                normal: ProgressPair {
                    done: 245,
                    total: 250,
                },
                steel_path: ProgressPair {
                    done: 113,
                    total: 250,
                },
                junctions: ProgressPair {
                    done: 11,
                    total: 13,
                },
                steel_path_junctions: ProgressPair {
                    done: 10,
                    total: 13,
                },
            }),
            ..Default::default()
        };
        let empty = BTreeSet::new();
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &[],
            catalog_recipes: &[],
            catalog_relics: &[],
            holdings: &[],
            pending_recipes: &[],
            mastery_xp: &[],
            owned_credits: 0,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &empty,
            mastery_plan_keep_mastered: &empty,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        let sc = proj
            .roadmap
            .easy
            .iter()
            .find(|r| r.name == "Star Chart")
            .expect("Star Chart row");
        assert_eq!(sc.access, RoadmapAccessKind::StarChart);
        assert_eq!(sc.mastery_xp_remaining, 5 * 63 + 2 * 1_000);

        let sp = proj
            .roadmap
            .easy
            .iter()
            .find(|r| r.name == "Steel Path")
            .expect("Steel Path row");
        assert_eq!(sp.access, RoadmapAccessKind::StarChart);
        assert_eq!(sp.mastery_xp_remaining, 137 * 63 + 3 * 1_000);
    }

    #[test]
    fn canonical_dedup_picks_real_ash_prime_merges_sirius_orion_and_rejects_doppelganger() {
        // 1. Stale synthetic Ash Prime sorts before real DE `/Lotus/Powersuits/Ninja/AshPrime`.
        let mut fake_ash = mk_item(
            "/Lotus/Powersuits/Ash/AshPrime",
            "Ash Prime",
            "Warframe",
            false,
            Some(30),
        );
        fake_ash.vaulted = true;
        fake_ash.texture_path =
            Some("/Lotus/Interface/Icons/StoreIcons/Warframes/AshPrime.png".to_owned());

        let mut real_ash = mk_item(
            "/Lotus/Powersuits/Ninja/AshPrime",
            "Ash Prime",
            "Warframe",
            false,
            None,
        );
        real_ash.vaulted = false;
        real_ash.texture_path =
            Some("/Lotus/Interface/Icons/StoreIcons/Primes/AshPrime.png!00_abc".to_owned());

        // 2. Sirius & Orion exports two suits for one Warframe.
        let orion = mk_item(
            "/Lotus/Powersuits/SiriusOrion/OrionSuit",
            "Orion & Sirius",
            "Warframe",
            false,
            None,
        );
        let sirius = mk_item(
            "/Lotus/Powersuits/SiriusOrion/SiriusSuit",
            "Sirius & Orion",
            "Warframe",
            false,
            None,
        );

        // 3. Doppelganger Grimoire must not shadow real Grimoire.
        let doppel = mk_item(
            "/Lotus/Weapons/Tenno/Grimoire/TnDoppelgangerGrimoire",
            "Grimoire",
            "Secondary",
            false,
            None,
        );
        let grimoire = mk_item(
            "/Lotus/Weapons/Tenno/Grimoire/TnGrimoire",
            "Grimoire",
            "Secondary",
            false,
            None,
        );
        assert_eq!(classify_mastery_category(&doppel), None);
        assert_eq!(
            classify_mastery_category(&grimoire),
            Some(MasteryCategory::Secondary)
        );

        let recipes = vec![
            CatalogRecipe {
                recipe_path: InternalPath::normalize(
                    "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeBlueprint",
                )
                .expect("valid"),
                result_path: real_ash.internal_path.clone(),
                result_count: 1,
                build_time_sec: Some(259_200),
                build_price: Some(25_000),
                ingredients: vec![],
                extra: Value::Null,
            },
            CatalogRecipe {
                recipe_path: InternalPath::normalize(
                    "/Lotus/Types/Recipes/WarframeRecipes/SiriusOrionBlueprint",
                )
                .expect("valid"),
                result_path: sirius.internal_path.clone(),
                result_count: 1,
                build_time_sec: Some(259_200),
                build_price: Some(25_000),
                ingredients: vec![],
                extra: Value::Null,
            },
        ];

        // Player mastered the Orion variant path — progress must merge into the single canonical row.
        let xp = vec![MasteryXpRecord {
            internal_path: orion.internal_path.clone(),
            xp: 900_000,
            mastered: true,
            helminth_subsumed: false,
            gilded: false,
        }];

        let catalog_items = vec![fake_ash, real_ash, orion, sirius, doppel, grimoire];
        let empty = BTreeSet::new();
        let extras = InventoryMasteryExtras::default();
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &catalog_items,
            catalog_recipes: &recipes,
            catalog_relics: &[],
            holdings: &[],
            pending_recipes: &[],
            mastery_xp: &xp,
            owned_credits: 0,
            personal_profile: None,
            inventory_extras: &extras,
            circuit_incarnons: &[],
            price_for_slug: |_| None,
            mastery_plan_pins: &empty,
            mastery_plan_keep_mastered: &empty,
            hide_founder: true,
            squad_size: 1,
            now_ms: 1_000,
        });

        let ash_rows: Vec<_> = proj
            .items
            .iter()
            .filter(|i| i.name == "Ash Prime")
            .collect();
        assert_eq!(ash_rows.len(), 1);
        assert_eq!(
            ash_rows[0].internal_path.as_str(),
            "/Lotus/Powersuits/Ninja/AshPrime"
        );
        assert!(!ash_rows[0].vaulted);

        let twin_rows: Vec<_> = proj
            .items
            .iter()
            .filter(|i| i.internal_path.as_str().contains("/SiriusOrion/"))
            .collect();
        assert_eq!(twin_rows.len(), 1);
        assert_eq!(twin_rows[0].name, "Sirius & Orion");
        assert_eq!(twin_rows[0].status, MasteryStatus::Mastered);

        let grim_rows: Vec<_> = proj.items.iter().filter(|i| i.name == "Grimoire").collect();
        assert_eq!(grim_rows.len(), 1);
        assert_eq!(
            grim_rows[0].internal_path.as_str(),
            "/Lotus/Weapons/Tenno/Grimoire/TnGrimoire"
        );
    }

    #[test]
    fn incarnon_genesis_prefers_adapter_icon_path_while_preserving_weapon_path() {
        let catalog_items = vec![
            CatalogItem {
                internal_path: InternalPath::normalize_lossy("/Lotus/Weapons/Tenno/Rifle/Rifle"),
                category: "Primary".to_owned(),
                name_en: "Braton".to_owned(),
                localized_names: BTreeMap::new(),
                mastery_req: Some(0),
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank: Some(30),
                texture_path: Some(
                    "/Lotus/Interface/Icons/StoreIcons/Weapons/PrimaryWeapons/Weapons/Braton.png"
                        .to_owned(),
                ),
                extra: json!({}),
            },
            CatalogItem {
                internal_path: InternalPath::normalize_lossy(
                    "/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/BratonIncarnonUnlocker",
                ),
                category: "Resource".to_owned(),
                name_en: "Braton Incarnon Genesis".to_owned(),
                localized_names: BTreeMap::new(),
                mastery_req: None,
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank: None,
                texture_path: Some(
                    "/Lotus/Interface/Icons/StoreIcons/Weapons/IncarnonWeapons/BratonIncarnonAdapter.png"
                        .to_owned(),
                ),
                extra: json!({}),
            },
            CatalogItem {
                internal_path: InternalPath::normalize_lossy("/Lotus/Weapons/ClanTech/Bio/BioWeapon"),
                category: "Primary".to_owned(),
                name_en: "Torid".to_owned(),
                localized_names: BTreeMap::new(),
                mastery_req: Some(4),
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank: Some(30),
                texture_path: Some(
                    "/Lotus/Interface/Icons/StoreIcons/Weapons/PrimaryWeapons/Weapons/Torid.png"
                        .to_owned(),
                ),
                extra: json!({}),
            },
            CatalogItem {
                internal_path: InternalPath::normalize_lossy(
                    "/Lotus/Weapons/Tenno/Zariman/LongGuns/PumpShotgun/ZarimanPumpShotgun",
                ),
                category: "Primary".to_owned(),
                name_en: "Felarx".to_owned(),
                localized_names: BTreeMap::new(),
                mastery_req: Some(14),
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank: Some(30),
                texture_path: Some(
                    "/Lotus/Interface/Icons/StoreIcons/Weapons/PrimaryWeapons/Weapons/ZarimanPumpShotgun.png"
                        .to_owned(),
                ),
                extra: json!({}),
            },
        ];

        let rows = build_incarnon_entries(
            &catalog_items,
            &[],
            &HashSet::new(),
            &BTreeMap::new(),
            &IncarnonInventoryState::default(),
            &[],
        );

        let braton = rows
            .iter()
            .find(|r| r.name == "Braton")
            .expect("Braton row");
        assert_eq!(
            braton.internal_path.as_ref().map(InternalPath::as_str),
            Some("/Lotus/Weapons/Tenno/Rifle/Rifle")
        );
        assert_eq!(
            braton.icon_path.as_ref().map(InternalPath::as_str),
            Some("/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/BratonIncarnonUnlocker")
        );

        // Without an adapter entry in the catalog, falls back to the weapon's own icon path.
        let torid = rows.iter().find(|r| r.name == "Torid").expect("Torid row");
        assert_eq!(
            torid.icon_path.as_ref().map(InternalPath::as_str),
            Some("/Lotus/Weapons/ClanTech/Bio/BioWeapon")
        );

        // Native Incarnon weapons use their own weapon path.
        let felarx = rows
            .iter()
            .find(|r| r.name == "Felarx")
            .expect("Felarx row");
        assert_eq!(
            felarx.icon_path.as_ref().map(InternalPath::as_str),
            Some("/Lotus/Weapons/Tenno/Zariman/LongGuns/PumpShotgun/ZarimanPumpShotgun")
        );
    }

    proptest! {
        #[test]
        fn mastery_rank_from_xp_roundtrip_invariant(xp in 0i64..5_000_000i64) {
            let (rank, into, for_next) = mastery_rank_from_xp(xp);
            prop_assert!(rank >= 0);
            prop_assert!(into >= 0 && into < for_next);
            prop_assert_eq!(mastery_xp_for_rank(rank) + into, xp);
            prop_assert_eq!(mastery_xp_for_rank(rank + 1) - mastery_xp_for_rank(rank), for_next);
        }
    }
}
