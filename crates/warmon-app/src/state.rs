//! Immutable per-domain state snapshots published by `warmon-app` via `tokio::sync::watch`
//! and consumed directly by `warmon-ui`'s 8-slice `UiStore` (`ADR-0006`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use warmon_domain::{
    AccountBinding, AppConfig, ArbiRun, ArbiScheduleEntry, BaroItemHistoryStats, CatalogItem,
    CatalogRecipe, CatalogRelic, CurrencyBalances, DailyWealthSnapshot, InventoryHolding,
    MarketAlertHit, MarketAlertRule, MasteryXpRecord, MissionRun, MyMarketOrder, MyRivenContract,
    NotificationLogEntry, OverlayConfig, OverlaySnapshot, OwnedRiven, PendingRecipe, PresenceHold,
    ProfitTakerRun, SyndicateStanding, TradeRecord, TriggerAction, WorkspacesConfig,
    WorldStateSnapshot,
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
#[derive(Debug, Clone, Default)]
pub struct CatalogState {
    pub item_count: usize,
    pub relic_count: usize,
    pub recipe_count: usize,
    pub hydrated_from_seed: bool,
    pub items: Vec<CatalogItem>,
    pub relics: Vec<CatalogRelic>,
    pub recipes: Vec<CatalogRecipe>,
    pub saved_wiki_searches: Vec<String>,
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
