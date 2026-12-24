//! Immutable per-domain state snapshots published by `warmon-app` via `tokio::sync::watch`
//! and consumed directly by `warmon-ui`'s 8-slice `UiStore` (`ADR-0006`).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use warmon_domain::{
    AccountBinding, AppConfig, ArbiScheduleEntry, AutoDailiesSnapshot, BaroItemHistoryStats,
    CatalogItem, CatalogRecipe, CatalogRelic, CurrencyBalances, DailiesTrackerState,
    DailyWealthSnapshot, InventoryHolding, InventoryMasteryExtras, KimGuideSolution,
    MarketAlertHit, MarketAlertRule, MasteryUiPrefs, MasteryXpRecord, MissionRun, MyMarketOrder,
    MyRivenContract, NotificationLogEntry, OverlayConfig, OverlaySnapshot, OwnedRiven,
    PendingRecipe, PersonalProfileSummary, PresenceHold, PriceSnapshot, SyndicateStanding,
    TradeRecord, TriggerAction, WorkspacesConfig, WorldStateSnapshot,
};
use warmon_network::NetworkHealth;
use warmon_storage::{CatalogSearchHit, DropSearchHit};

/// Slice 1: Inventory holdings, currencies, rivens, pending builds, syndicates, mastery.
#[derive(Debug, Clone, Default)]
pub struct InventoryState {
    pub account_binding: Option<AccountBinding>,
    pub last_sync_ms: Option<i64>,
    pub holdings: Vec<InventoryHolding>,
    pub rivens: Vec<OwnedRiven>,
    pub pending_recipes: Vec<PendingRecipe>,
    pub syndicates: Vec<SyndicateStanding>,
    pub mastery_xp: Vec<MasteryXpRecord>,
    pub currencies: CurrencyBalances,
    pub mastery_extras: InventoryMasteryExtras,
    pub personal_profile: Option<PersonalProfileSummary>,
    pub profile_refreshing: bool,
    pub profile_last_error: Option<String>,
    pub mastery_plan_pins: BTreeSet<String>,
    pub mastery_plan_keep_mastered: BTreeSet<String>,
    pub mastery_prefs: MasteryUiPrefs,
}

/// Slice 2: `warframe.market` session, presence, active orders, trades, daily wealth.
#[derive(Debug, Clone, Default)]
pub struct MarketState {
    pub authenticated: bool,
    pub market_slug: Option<String>,
    pub presence: Option<PresenceHold>,
    pub my_orders: Vec<MyMarketOrder>,
    pub my_riven_contracts: Vec<MyRivenContract>,
    pub trades: Vec<TradeRecord>,
    pub daily_wealth: Vec<DailyWealthSnapshot>,
    pub incomplete_bulk_intents: usize,
    pub price_snapshots: Arc<HashMap<(String, i32, String), PriceSnapshot>>,
    pub hydrating_prices: bool,
    pub hydrating_prices_done: usize,
    pub hydrating_prices_total: usize,
}

impl MarketState {
    /// Resolve cached integer Platinum valuation for a `(market_slug, mod_rank, subtype)` variant,
    /// falling back to the unranked/default variant `(-1, "")` when an exact variant snapshot is absent.
    pub fn primary_plat_for(&self, market_slug: &str, mod_rank: i32, subtype: &str) -> Option<i64> {
        let snap = self
            .price_snapshots
            .get(&(market_slug.to_owned(), mod_rank, subtype.to_owned()))
            .or_else(|| {
                self.price_snapshots
                    .get(&(market_slug.to_owned(), -1, String::new()))
            })
            .or_else(|| {
                self.price_snapshots
                    .get(&(market_slug.to_owned(), 0, String::new()))
            })?;
        snap.primary_price().map(|p| p.round().max(1.0) as i64)
    }
}

/// Slice 3: Live & pure-math World State, Arbitration schedule, Baro history, Dailies checklist.
#[derive(Debug, Clone, Default)]
pub struct WorldState {
    pub snapshot: WorldStateSnapshot,
    pub arbi_schedule: Vec<ArbiScheduleEntry>,
    pub favorite_arbi_nodes: BTreeSet<String>,
    pub baro_history: Vec<BaroItemHistoryStats>,
    pub checked_dailies: BTreeSet<String>,
    pub dailies: DailiesTrackerState,
    pub auto_dailies: AutoDailiesSnapshot,
}

/// Slice 4: Game telemetry, process, and health diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryHealth {
    pub game_running: bool,
    pub game_pid: Option<u32>,
    pub real_time_status: String,
    pub memory_read_status: String,
    pub ee_log_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayHealth {
    pub presentation_tier: String,
    pub capture_transport: String,
    pub hotkey_backend: String,
    pub ocr_assets_ready: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimOverlayState {
    pub visible: bool,
    pub solution: Option<KimGuideSolution>,
    pub account_synced: bool,
    pub account_character_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct TelemetryState {
    pub telemetry_health: TelemetryHealth,
    pub network_health: NetworkHealth,
    pub overlay_health: OverlayHealth,
    pub overlay_snapshot: OverlaySnapshot,
    pub kim_overlay: KimOverlayState,
    pub last_trigger: Option<TriggerAction>,
}

/// Slice 5: Mission run history.
#[derive(Debug, Clone, Default)]
pub struct RunsState {
    pub mission_runs: Vec<MissionRun>,
}

/// Slice 6: Static/semi-static catalog summary & saved wiki searches.
/// Heavy immutable tables (`items`, `items_by_path`, `relics`, `recipes`, `recipes_by_path`) are
/// `Arc`-shared so publishing icon path updates clones in O(1) with zero multi-megabyte heap copies.
#[derive(Debug, Clone, Default)]
pub struct CatalogState {
    pub item_count: usize,
    pub relic_count: usize,
    pub recipe_count: usize,
    pub hydrated_from_seed: bool,
    pub syncing: bool,
    pub items: Arc<Vec<CatalogItem>>,
    pub items_by_path: Arc<HashMap<String, usize>>,
    pub icon_paths: HashMap<String, PathBuf>,
    /// Per-key monotonic cache revision used to reject delayed out-of-order icon batch
    /// publications after a newer batch has already evicted the key.
    pub icon_path_revisions: HashMap<String, u64>,
    pub ui_icons: HashMap<String, PathBuf>,
    pub relics: Arc<Vec<CatalogRelic>>,
    pub recipes: Arc<Vec<CatalogRecipe>>,
    pub recipes_by_path: Arc<HashMap<String, usize>>,
    pub saved_wiki_searches: Vec<String>,
}

impl CatalogState {
    /// Build an O(1) index map from `items` (stores 8-byte indices instead of duplicating items).
    pub fn build_index(items: &[CatalogItem]) -> HashMap<String, usize> {
        let mut map = HashMap::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            map.insert(item.internal_path.as_str().to_owned(), idx);
        }
        map
    }

    /// Build an O(1) index map from `recipes` keyed by `recipe_path`.
    pub fn build_recipe_index(recipes: &[CatalogRecipe]) -> HashMap<String, usize> {
        let mut map = HashMap::with_capacity(recipes.len());
        for (idx, recipe) in recipes.iter().enumerate() {
            map.insert(recipe.recipe_path.as_str().to_owned(), idx);
        }
        map
    }

    /// Look up a `CatalogItem` by canonical `InternalPath` (handling `/Lotus/StoreItems/` aliases).
    pub fn lookup_item(&self, internal_path: &str) -> Option<&CatalogItem> {
        if let Some(&idx) = self.items_by_path.get(internal_path) {
            return self.items.get(idx);
        }
        if let Some(stripped) = internal_path.strip_prefix("/Lotus/StoreItems/") {
            let alt = format!("/Lotus/{stripped}");
            if let Some(&idx) = self.items_by_path.get(&alt) {
                return self.items.get(idx);
            }
        }
        None
    }

    /// Look up a `CatalogRecipe` by its blueprint `recipe_path` (handling `/Lotus/StoreItems/` aliases).
    pub fn lookup_recipe(&self, recipe_path: &str) -> Option<&CatalogRecipe> {
        if let Some(&idx) = self.recipes_by_path.get(recipe_path) {
            return self.recipes.get(idx);
        }
        if let Some(stripped) = recipe_path.strip_prefix("/Lotus/StoreItems/") {
            let alt = format!("/Lotus/{stripped}");
            if let Some(&idx) = self.recipes_by_path.get(&alt) {
                return self.recipes.get(idx);
            }
        }
        None
    }

    /// Resolve a clean human-readable display name for any `InternalPath`.
    pub fn display_name_for(&self, internal_path: &str) -> String {
        if let Some(item) = self.lookup_item(internal_path)
            && !item.name_en.is_empty()
        {
            return item.name_en.clone();
        }
        if let Some(recipe) = self.lookup_recipe(internal_path)
            && let Some(res_item) = self.lookup_item(recipe.result_path.as_str())
            && !res_item.name_en.is_empty()
        {
            return if res_item.name_en.ends_with("Blueprint") {
                res_item.name_en.clone()
            } else {
                format!("{} Blueprint", res_item.name_en)
            };
        }
        humanize_internal_path(internal_path)
    }

    /// Resolve downloadable `(texture_path, wfm_thumb)` for `internal_path`, falling back to the
    /// recipe's result item when a blueprint itself lacks a direct catalog entry or texture.
    pub fn lookup_icon_sources(&self, internal_path: &str) -> (Option<String>, Option<String>) {
        let extract = |item: &CatalogItem| -> (Option<String>, Option<String>) {
            let tex = item.texture_path.clone().filter(|s| !s.is_empty());
            let thumb = item
                .extra
                .get("wfm_thumb")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            (tex, thumb)
        };

        let (mut tex, mut thumb) = self
            .lookup_item(internal_path)
            .map_or((None, None), extract);
        if (tex.is_none() || thumb.is_none())
            && let Some(recipe) = self.lookup_recipe(internal_path)
            && let Some(res_item) = self.lookup_item(recipe.result_path.as_str())
        {
            let (r_tex, r_thumb) = extract(res_item);
            if tex.is_none() {
                tex = r_tex;
            }
            if thumb.is_none() {
                thumb = r_thumb;
            }
        }
        (tex, thumb)
    }

    /// Look up a local disk icon path for `internal_path` (strictly local files, never remote URLs).
    pub fn local_icon_for(&self, internal_path: &str) -> Option<&PathBuf> {
        let lookup_direct = |p: &str| -> Option<&PathBuf> {
            self.icon_paths.get(p).or_else(|| {
                p.strip_prefix("/Lotus/StoreItems/")
                    .and_then(|s| self.icon_paths.get(&format!("/Lotus/{s}")))
            })
        };
        lookup_direct(internal_path).or_else(|| {
            self.lookup_recipe(internal_path)
                .and_then(|rec| lookup_direct(rec.result_path.as_str()))
        })
    }

    /// Look up a cached official Warframe UI icon (`platinum`, `ducats`, `nav_foundry`, `pol_madurai`, etc.).
    pub fn ui_icon_for(&self, key: &str) -> Option<&PathBuf> {
        self.ui_icons.get(key)
    }
}

/// Convert a raw Warframe internal path tail (`PrimeChassisBlueprint`, `TnoLmgPrime`) into readable text.
pub fn humanize_internal_path(internal_path: &str) -> String {
    let tail = internal_path.rsplit('/').next().unwrap_or(internal_path);
    let mut out = String::with_capacity(tail.len() + 8);
    let mut prev_lower = false;
    let mut prev_alpha = false;
    for ch in tail.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            prev_lower = false;
            prev_alpha = false;
            continue;
        }
        if ((ch.is_ascii_uppercase() && prev_lower) || (ch.is_ascii_digit() && prev_alpha))
            && !out.is_empty()
            && !out.ends_with(' ')
        {
            out.push(' ');
        }
        out.push(ch);
        prev_lower = ch.is_ascii_lowercase();
        prev_alpha = ch.is_ascii_alphabetic();
    }
    out.trim().to_owned()
}

/// Slice 7: Market alerts, hit history, notification history, and notification health.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationHealth {
    pub native_backend: String,
    pub audio_backend: String,
    pub keyring_status: String,
    pub active_gate_state: String,
    pub webhook_queue_depth: usize,
}

#[derive(Debug, Clone, Default)]
pub struct AlertsState {
    pub rules: Vec<MarketAlertRule>,
    pub hits: Vec<MarketAlertHit>,
    pub notification_log: Vec<NotificationLogEntry>,
    pub unread_count: usize,
    pub health: NotificationHealth,
}

/// Slice 8: Active TOML configurations (`config.toml`, `overlay.toml`, `workspaces.toml`).
#[derive(Debug, Clone, Default)]
pub struct ConfigState {
    pub safe_mode: bool,
    pub data_dir_display: String,
    pub config: AppConfig,
    pub overlay: OverlayConfig,
    pub workspaces: WorkspacesConfig,
}

/// Wiki search mode (`docs/spec/10-views-market-stats-wiki.md §4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WikiSearchMode {
    Item,
    Place,
    Enemy,
}

/// Off-thread Wiki `FTS5` search projection (capped at 200 matches with truncation indicator).
#[derive(Debug, Clone, Default)]
pub struct WikiSearchResult {
    pub query: String,
    pub items: Vec<CatalogSearchHit>,
    pub drops: Vec<DropSearchHit>,
    pub truncated: bool,
}
