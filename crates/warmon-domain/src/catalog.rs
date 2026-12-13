//! Canonical Warframe catalog, relic, drop-source, riven-meta, and seed-bundle domain models.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{InternalPath, MarketSlug};

/// All 14 DE Public Export game-data locales plus `Auto` (from `EE.cfg`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameDataLocale {
    #[default]
    Auto,
    En,
    De,
    Es,
    Fr,
    It,
    Ja,
    Ko,
    Pl,
    Pt,
    Ru,
    Th,
    Tr,
    Uk,
    Zh,
}

impl GameDataLocale {
    pub const ALL_EXPLICIT: [Self; 14] = [
        Self::En,
        Self::De,
        Self::Es,
        Self::Fr,
        Self::It,
        Self::Ja,
        Self::Ko,
        Self::Pl,
        Self::Pt,
        Self::Ru,
        Self::Th,
        Self::Tr,
        Self::Uk,
        Self::Zh,
    ];

    pub fn de_code(self) -> &'static str {
        match self {
            Self::Auto | Self::En => "en",
            Self::De => "de",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::It => "it",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Pl => "pl",
            Self::Pt => "pt",
            Self::Ru => "ru",
            Self::Th => "th",
            Self::Tr => "tr",
            Self::Uk => "uk",
            Self::Zh => "zh",
        }
    }
}

/// Static game entity defined by Warframe, keyed by canonical `InternalPath`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogItem {
    pub internal_path: InternalPath,
    pub category: String,
    pub name_en: String,
    #[serde(default)]
    pub localized_names: BTreeMap<String, String>,
    pub mastery_req: Option<i32>,
    #[serde(default)]
    pub tradable: bool,
    #[serde(default)]
    pub vaulted: bool,
    pub ducats: Option<i32>,
    pub max_rank: Option<i32>,
    pub texture_path: Option<String>,
    #[serde(default)]
    pub extra: Value,
}

impl CatalogItem {
    /// Resolve display name for `locale`, falling back cleanly to `name_en`.
    pub fn display_name(&self, locale: GameDataLocale) -> &str {
        let code = locale.de_code();
        self.localized_names
            .get(code)
            .filter(|s| !s.is_empty())
            .map_or(self.name_en.as_str(), String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeIngredient {
    pub ingredient_path: InternalPath,
    pub count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogRecipe {
    pub recipe_path: InternalPath,
    pub result_path: InternalPath,
    #[serde(default = "default_one")]
    pub result_count: i64,
    pub build_time_sec: Option<i64>,
    pub build_price: Option<i64>,
    #[serde(default)]
    pub ingredients: Vec<RecipeIngredient>,
    #[serde(default)]
    pub extra: Value,
}

fn default_one() -> i64 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RelicTier {
    Lith,
    Meso,
    Neo,
    Axi,
    Requiem,
    Omnia,
}

impl RelicTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lith => "Lith",
            Self::Meso => "Meso",
            Self::Neo => "Neo",
            Self::Axi => "Axi",
            Self::Requiem => "Requiem",
            Self::Omnia => "Omnia",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "lith" | "voidt1" => Some(Self::Lith),
            "meso" | "voidt2" => Some(Self::Meso),
            "neo" | "voidt3" => Some(Self::Neo),
            "axi" | "voidt4" => Some(Self::Axi),
            "requiem" | "voidt5" => Some(Self::Requiem),
            "omnia" | "voidt6" => Some(Self::Omnia),
            _ => None,
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum RelicRefinement {
    #[default]
    Intact,
    Exceptional,
    Flawless,
    Radiant,
}

impl RelicRefinement {
    pub const ALL: [Self; 4] = [
        Self::Intact,
        Self::Exceptional,
        Self::Flawless,
        Self::Radiant,
    ];

    pub fn as_subtype(self) -> &'static str {
        match self {
            Self::Intact => "intact",
            Self::Exceptional => "exceptional",
            Self::Flawless => "flawless",
            Self::Radiant => "radiant",
        }
    }

    /// Standard Warframe per-slot drop probability for a given rarity tier.
    pub fn slot_chance(self, rarity: &str) -> f64 {
        match (self, rarity.to_ascii_lowercase().as_str()) {
            (Self::Intact, "common") => 0.2533,
            (Self::Intact, "uncommon") => 0.11,
            (Self::Intact, "rare") => 0.02,
            (Self::Exceptional, "common") => 0.2333,
            (Self::Exceptional, "uncommon") => 0.13,
            (Self::Exceptional, "rare") => 0.04,
            (Self::Flawless, "common") | (Self::Radiant, "uncommon") => 0.20,
            (Self::Flawless, "uncommon") => 0.17,
            (Self::Flawless, "rare") => 0.06,
            (Self::Radiant, "common") => 0.1667,
            (Self::Radiant, "rare") => 0.10,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelicReward {
    pub reward_name: String,
    pub reward_internal_path: Option<InternalPath>,
    pub reward_market_slug: Option<MarketSlug>,
    pub rarity: String,
    pub chance_intact: f64,
    pub ducats: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogRelic {
    pub relic_path: InternalPath,
    pub tier: String,
    pub code: String,
    pub name_en: String,
    pub market_slug: Option<MarketSlug>,
    #[serde(default)]
    pub vaulted: bool,
    #[serde(default)]
    pub rewards: Vec<RelicReward>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DropSource {
    pub item_name: String,
    pub internal_path: Option<InternalPath>,
    pub source_kind: String,
    pub location: String,
    pub rotation: Option<String>,
    pub rarity: Option<String>,
    pub chance: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RivenWeaponMeta {
    pub slug: String,
    pub internal_path: Option<InternalPath>,
    pub weapon_group: Option<String>,
    pub riven_type: Option<String>,
    pub disposition: Option<f64>,
    #[serde(default)]
    pub extra: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RivenAttributeMeta {
    pub url_name: String,
    pub effect: String,
    #[serde(default)]
    pub positive_only: bool,
    #[serde(default)]
    pub negative_only: bool,
    pub exclusive_to: Option<Vec<String>>,
    #[serde(default)]
    pub extra: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RivenGoodRoll {
    pub weapon_key: String,
    #[serde(default)]
    pub mandatory: Vec<String>,
    #[serde(default)]
    pub optional: Vec<String>,
    #[serde(default)]
    pub accepted_bad: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArbiScheduleEntry {
    pub epoch_sec: i64,
    pub node_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WfmCatalogItem {
    pub item_id: String,
    pub slug: MarketSlug,
    pub internal_path: Option<InternalPath>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub ducats: Option<i32>,
    pub trading_tax: Option<i64>,
    #[serde(default = "default_true")]
    pub tradable: bool,
    #[serde(default)]
    pub set_root: bool,
    pub max_rank: Option<i32>,
    #[serde(default)]
    pub subtypes: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WfmSetPart {
    pub set_slug: MarketSlug,
    pub part_slug: MarketSlug,
    #[serde(default = "default_one_i32")]
    pub quantity_in_set: i32,
}

fn default_one_i32() -> i32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaroVisitItem {
    pub internal_path: InternalPath,
    pub item_name: String,
    pub ducats: Option<i32>,
    pub credits: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaroVisit {
    pub visit_id: String,
    pub arrived_at_ms: i64,
    pub departed_at_ms: Option<i64>,
    pub relay_location: Option<String>,
    pub source: String,
    #[serde(default)]
    pub items: Vec<BaroVisitItem>,
}

/// Offline catalog & Baro seed bundle (hydrated from `seed-baseline.zst` or `synthetic_seed.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeedBundle {
    pub schema_version: u32,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub catalog_items: Vec<CatalogItem>,
    #[serde(default)]
    pub catalog_recipes: Vec<CatalogRecipe>,
    #[serde(default)]
    pub catalog_relics: Vec<CatalogRelic>,
    #[serde(default)]
    pub catalog_drops: Vec<DropSource>,
    #[serde(default)]
    pub catalog_riven_weapons: Vec<RivenWeaponMeta>,
    #[serde(default)]
    pub catalog_riven_attributes: Vec<RivenAttributeMeta>,
    #[serde(default)]
    pub catalog_riven_good_rolls: Vec<RivenGoodRoll>,
    #[serde(default)]
    pub arbi_schedule: Vec<ArbiScheduleEntry>,
    #[serde(default)]
    pub wfm_items: Vec<WfmCatalogItem>,
    #[serde(default)]
    pub wfm_item_sets: Vec<WfmSetPart>,
    #[serde(default)]
    pub baro_visits: Vec<BaroVisit>,
}
