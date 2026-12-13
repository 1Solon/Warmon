//! Canonical domain identifiers matching `GLOSSARY.md`.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::DomainError;

const STORE_ITEMS_PREFIX: &str = "/Lotus/StoreItems/";
const LOTUS_PREFIX: &str = "/Lotus/";

/// Canonical normalized Warframe asset identifier for a Catalog Item.
///
/// Strips `/Lotus/StoreItems/` -> `/Lotus/` while preserving DE case sensitivity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InternalPath(String);

impl InternalPath {
    /// Normalize a raw Warframe path into a canonical `InternalPath`.
    pub fn normalize(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(DomainError::InvalidInternalPath(
                "path cannot be empty".into(),
            ));
        }
        let normalized = if let Some(rest) = trimmed.strip_prefix(STORE_ITEMS_PREFIX) {
            format!("{LOTUS_PREFIX}{rest}")
        } else {
            trimmed.to_owned()
        };
        Ok(Self(normalized))
    }

    /// Normalize a raw path without failing on empty input (returns empty string if blank).
    pub fn normalize_lossy(raw: &str) -> Self {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix(STORE_ITEMS_PREFIX) {
            Self(format!("{LOTUS_PREFIX}{rest}"))
        } else {
            Self(trimmed.to_owned())
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for InternalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Canonical lowercase identifier for a Market Item or `warframe.market` user profile.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MarketSlug(String);

impl MarketSlug {
    pub fn new(raw: &str) -> Result<Self, DomainError> {
        let normalized = raw.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(DomainError::InvalidMarketSlug(
                "slug cannot be empty".into(),
            ));
        }
        Ok(Self(normalized))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for MarketSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Unique pricing and matching identity of a tradable item.
///
/// Uses non-null composite sentinels matching SQLite storage invariants:
/// - `mod_rank`: `-1` when rankless/unapplicable, `0..=10` for explicit ranks.
/// - `subtype`: `""` when unapplicable; relic variants default to `"intact"`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MarketVariant {
    pub market_slug: MarketSlug,
    pub mod_rank: i32,
    pub subtype: String,
}

impl MarketVariant {
    pub const RANKLESS: i32 = -1;

    pub fn new(market_slug: MarketSlug, mod_rank: Option<i32>, subtype: Option<&str>) -> Self {
        let clean_subtype = subtype
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "atragraph")
            .unwrap_or_default();
        Self {
            market_slug,
            mod_rank: mod_rank.unwrap_or(Self::RANKLESS),
            subtype: clean_subtype,
        }
    }

    pub fn for_relic(market_slug: MarketSlug, refinement: Option<&str>) -> Self {
        let subtype = refinement
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "intact".to_owned());
        Self {
            market_slug,
            mod_rank: Self::RANKLESS,
            subtype,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn internal_path_strips_store_items_prefix_preserving_case() {
        let p = InternalPath::normalize(
            "/Lotus/StoreItems/Types/Recipes/WarframeRecipes/AshPrimeBlueprint",
        )
        .expect("valid path");
        assert_eq!(
            p.as_str(),
            "/Lotus/Types/Recipes/WarframeRecipes/AshPrimeBlueprint"
        );
    }

    #[test]
    fn market_slug_is_strictly_lowercase() {
        let slug = MarketSlug::new("  Ash_Prime_Set ").expect("valid slug");
        assert_eq!(slug.as_str(), "ash_prime_set");
    }

    #[test]
    fn market_variant_filters_atragraph_and_defaults_relic_intact() {
        let slug = MarketSlug::new("meso_a1_relic").expect("valid");
        let relic = MarketVariant::for_relic(slug.clone(), None);
        assert_eq!(relic.mod_rank, -1);
        assert_eq!(relic.subtype, "intact");

        let mod_var = MarketVariant::new(slug, Some(5), Some("atragraph"));
        assert_eq!(mod_var.mod_rank, 5);
        assert_eq!(mod_var.subtype, "");
    }

    proptest! {
        #[test]
        fn internal_path_normalization_is_idempotent(suffix in "[A-Za-z0-9/_-]{1,64}") {
            let input = format!("/Lotus/StoreItems/{suffix}");
            let once = InternalPath::normalize(&input).expect("valid");
            let twice = InternalPath::normalize(once.as_str()).expect("valid");
            prop_assert_eq!(once.as_str(), twice.as_str());
            prop_assert!(!once.as_str().starts_with("/Lotus/StoreItems/"));
        }
    }
}
