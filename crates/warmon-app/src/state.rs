//! Immutable per-domain state snapshots published by `warmon-app` via `tokio::sync::watch`
//! and consumed directly by `warmon-ui`'s 8-slice `UiStore` (`ADR-0006`).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use warmon_domain::{
    AccountBinding, AppConfig, ArbiRun, ArbiScheduleEntry, AutoDailiesSnapshot,
    BaroItemHistoryStats, CatalogItem, CatalogRecipe, CatalogRelic, CurrencyBalances,
    DailiesTrackerState, DailyWealthSnapshot, InventoryHolding, MarketAlertHit, MarketAlertRule,
    MasteryXpRecord, MissionRun, MyMarketOrder, MyRivenContract, NotificationLogEntry,
    OverlayConfig, OverlaySnapshot, OwnedRiven, PendingRecipe, PresenceHold, ProfitTakerRun,
    SyndicateStanding, TradeRecord, TriggerAction, WorkspacesConfig, WorldStateSnapshot,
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

#[derive(Debug, Clone, Default)]
pub struct TelemetryState {
    pub telemetry_health: TelemetryHealth,
    pub network_health: NetworkHealth,
    pub overlay_health: OverlayHealth,
    pub overlay_snapshot: OverlaySnapshot,
    pub last_trigger: Option<TriggerAction>,
}

/// Slice 5: Mission, Arbitration, and Profit-Taker run histories.
#[derive(Debug, Clone, Default)]
pub struct RunsState {
    pub mission_runs: Vec<MissionRun>,
    pub arbi_runs: Vec<ArbiRun>,
    pub pt_runs: Vec<ProfitTakerRun>,
}

/// Slice 6: Static/semi-static catalog summary & saved wiki searches.
/// Heavy immutable tables (`items`, `items_by_path`, `relics`, `recipes`) are `Arc`-shared so
/// publishing icon path updates clones in O(1) with zero multi-megabyte heap copies.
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
    pub ui_icons: HashMap<String, PathBuf>,
    pub relics: Arc<Vec<CatalogRelic>>,
    pub recipes: Arc<Vec<CatalogRecipe>>,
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

    /// Resolve a clean human-readable display name for any `InternalPath`.
    pub fn display_name_for(&self, internal_path: &str) -> String {
        if let Some(item) = self.lookup_item(internal_path)
            && !item.name_en.is_empty()
        {
            return item.name_en.clone();
        }
        humanize_internal_path(internal_path)
    }

    /// Look up a local disk icon path for `internal_path` (strictly local files, never remote URLs).
    pub fn local_icon_for(&self, internal_path: &str) -> Option<&PathBuf> {
        self.icon_paths.get(internal_path).or_else(|| {
            internal_path
                .strip_prefix("/Lotus/StoreItems/")
                .and_then(|s| self.icon_paths.get(&format!("/Lotus/{s}")))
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
