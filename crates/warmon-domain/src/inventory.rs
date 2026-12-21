//! Inventory, Inventory Holdings, Personal Profile, and Account Binding domain types.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{InternalPath, InventoryMasteryExtras};

/// Mutually exclusive inventory acquisition source (defaults to `None` per ADR-0002).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InventorySource {
    #[default]
    None,
    LiveMemory,
    InventoryFile,
    AlecaFrame,
}

/// Single-account binding recorded in `user.db` (never stores session `nonce`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBinding {
    pub account_id: String,
    pub display_name: Option<String>,
    pub bound_at_ms: i64,
    pub updated_at_ms: i64,
}

/// An owned stack or unique instance inside the player's Inventory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InventoryHolding {
    pub internal_path: InternalPath,
    /// `""` for stackable items; Mongo `$oid` for unique instances.
    pub item_oid: String,
    pub category: String,
    /// `-1` when rankless/unapplicable; `0..=10` for ranked mods/arcanes.
    pub mod_rank: i32,
    /// `""` when unapplicable; relic refinements default to `"intact"`.
    pub subtype: String,
    pub quantity: i64,
    pub xp: Option<i64>,
    pub forma_count: Option<i32>,
    pub polarized: Option<i32>,
    #[serde(default)]
    pub equipped: bool,
    #[serde(default)]
    pub extra: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnedRiven {
    pub item_oid: String,
    pub internal_path: InternalPath,
    pub compat_path: Option<InternalPath>,
    pub weapon_slug: Option<String>,
    pub polarity: Option<String>,
    pub mastery_req: Option<i32>,
    pub rerolls: i32,
    pub mod_rank: i32,
    pub is_veiled: bool,
    pub challenge_json: Option<String>,
    pub fingerprint_raw: Option<String>,
    pub buffs_json: Option<String>,
    pub curse_json: Option<String>,
    /// Lossless unsigned 64-bit decimal seed string.
    pub seed_u64_text: Option<String>,
    #[serde(default)]
    pub extra: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRecipe {
    pub item_oid: String,
    pub internal_path: InternalPath,
    pub completion_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyndicateStanding {
    pub syndicate_tag: String,
    pub standing: i64,
    pub title_rank: i32,
    pub daily_cap_remaining: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MasteryXpRecord {
    pub internal_path: InternalPath,
    pub xp: i64,
    pub mastered: bool,
    pub helminth_subsumed: bool,
    pub gilded: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrencyBalances {
    pub platinum: i64,
    pub regular_credits: i64,
    pub endo: i64,
    pub ducats: i64,
    pub aya: i64,
    pub vitus_essence: i64,
    pub updated_at_ms: i64,
}

/// Complete normalized inventory payload applied atomically to `user.db`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NormalizedInventory {
    pub account_id: Option<String>,
    pub display_name: Option<String>,
    pub last_inventory_sync_oid: Option<String>,
    pub sync_at_ms: i64,
    pub holdings: Vec<InventoryHolding>,
    pub rivens: Vec<OwnedRiven>,
    pub pending_recipes: Vec<PendingRecipe>,
    pub syndicates: Vec<SyndicateStanding>,
    pub mastery_xp: Vec<MasteryXpRecord>,
    pub currencies: CurrencyBalances,
    #[serde(default)]
    pub mastery_extras: InventoryMasteryExtras,
}

/// Decode UTC milliseconds from a 24-hex Mongo ObjectId (`first_8_hex * 1000`).
pub fn decode_mongo_oid_ms(oid: &str) -> Option<i64> {
    if oid.len() != 24 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let secs = i64::from_str_radix(&oid[..8], 16).ok()?;
    secs.checked_mul(1_000)
}
