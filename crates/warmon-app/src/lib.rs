//! Headless WarMon application runtime, Tokio orchestrator, and 3-primitive `AppHandle`.

pub mod config_worker;
pub mod diagnostics;
pub mod icon_worker;
pub mod importers;
pub mod inventory_sync;
pub mod kim_worker;
pub mod state;
pub mod telemetry_loop;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use warmon_domain::{
    AppConfig, BulkSellIntent, ChecklistUserPeriod, DailiesTrackerState, GameEventKind,
    InventorySource, KimDialogueGraph, KimOptimizeMode, KimRomanceGroup, MarketAlertRule,
    MarketSlug, MarketVariant, MasteryUiPrefs, MissionRun, MyMarketOrder, MyRivenContract,
    NormalizedInventory, NotificationLogEntry, OverlayConfig, OverlayEffect, OverlayInput,
    OverlayOrchestrator, OverlayRole, OverlaySnapshot, PresenceHold, PrivacyScrubber, SeedBundle,
    TelemetryInput, TelemetryReducer, TradeOrderMatch, TradeRecord, TriggerAction,
    VendorWeaponOffering, WindowPresentation, WorkspacesConfig, WorldStateSnapshot,
    compute_baro_item_history, decode_inventory_payload, evaluate_auto_dailies,
    extract_kim_account_state, match_trade_to_orders, offline_world_state,
    parse_personal_profile_json, reconcile_in_flight_intents,
};
use warmon_network::{
    CatalogSyncClient, Clock, IconFetcher, KimClient, NetworkHealth, OFFICIAL_WARFRAME_UI_ICONS,
    RequestPriority, SystemClock, WarframeApiClient, WfmClient, WorldStateClient,
    compact_oversized_cached_icons, parse_wiki_baro_trades, parse_wiki_vendor_weapons,
};
use warmon_platform::ipc::{IpcCommand, IpcServerGuard, SingleInstanceAcquisition};
use warmon_platform::{GameAuthToken, GameMemoryReader, GameProcessTracker};
use warmon_storage::{
    CacheDb, CatalogReplacePolicy, DataPaths, SyncMeta, UserDb, load_toml_or_default,
};

use icon_worker::{IconWorkerDeps, preload_cached_icon_paths, spawn_icon_worker};
use inventory_sync::{
    PendingMissionMeta, PostEomValidation, acquire_inventory_payload, apply_post_eom_inventory,
    commit_and_publish_inventory, is_fresher_inventory, perform_inventory_sync,
    sync_kim_account_if_changed,
};
use telemetry_loop::{TelemetryLoopDeps, spawn_telemetry_loop};

pub use state::{
    AlertsState, CatalogState, ConfigState, InventoryState, KimOverlayState, MarketState,
    NotificationHealth, OverlayHealth, RunsState, TelemetryHealth, TelemetryState, WikiSearchMode,
    WikiSearchResult, WorldState,
};

const SYNTHETIC_SEED_FALLBACK: &str =
    include_str!("../../../tests/fixtures/seed/synthetic_seed.json");
const WIKI_RESULT_CAP: usize = 200;
pub(crate) const EE_LOG_POLL_MS: u64 = 100;
pub(crate) const POST_EOM_SYNC_DELAY_MS: u64 = 3_000;
const POST_EOM_HEAP_RETRY_GAP_MS: u64 = 1_000;
pub(crate) const LOGIN_SYNC_DELAY_MS: u64 = 250;
const WORLD_REFRESH_ACTIVE_MS: u64 = 60_000;
const WORLD_REFRESH_IDLE_MS: u64 = 300_000;
const WORLD_REFRESH_EXPIRY_MIN_GAP_MS: u64 = 15_000;
pub(crate) const ICON_FLUSH_BATCH_SIZE: usize = 6;
pub(crate) const ICON_FLUSH_INTERVAL_MS: u64 = 150;
const LIVE_CATALOG_SYNC_KEY: &str = "live_catalog_sync";
const LIVE_CATALOG_SCHEMA_VER: &str = "v3-clean-live-replace";

/// Application runtime error type.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("storage error: {0}")]
    Storage(#[from] warmon_storage::StorageError),
    #[error("network error: {0}")]
    Network(#[from] warmon_network::NetworkError),
    #[error("ocr error: {0}")]
    Ocr(#[from] warmon_ocr::OcrError),
    #[error("platform error: {0}")]
    Platform(#[from] warmon_platform::PlatformError),
    #[error("runtime error: {0}")]
    Runtime(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Startup configuration passed from the CLI / shell into `warmon-app`.
#[derive(Debug, Clone)]
pub struct AppBootConfig {
    pub data_dir: PathBuf,
    pub safe_mode: bool,
}

/// Legacy lightweight status snapshot (also mirrored into `TelemetryState` & `ConfigState`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStatusSnapshot {
    pub data_dir: String,
    pub safe_mode: bool,
    pub network_health: NetworkHealth,
    pub last_trigger: Option<TriggerAction>,
}

/// Discrete KIM messenger telemetry events forwarded from `EE.log` / real-time debug stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KimTelemetryEvent {
    MessengerOpened,
    DialogueStarted { convo_id: String },
    NodeVisited { node_id: usize, handle: String },
    ChoicesPopulated,
    DialogueSaved { convo_id: String },
    DialogueClosed,
    DialogueQueued { character: String, convo_id: String },
    SessionRecovered(warmon_domain::BootstrapKimSession),
    GameFocusChanged { focused: bool },
}

/// Typed intents dispatched from UI or IPC into `warmon-app`.
#[derive(Debug)]
pub enum AppCommand {
    Trigger(TriggerAction),
    Ping {
        reply: oneshot::Sender<bool>,
    },
    RefreshWorldState,
    RefreshCatalog,
    SyncBaroHistory,
    SearchWiki {
        mode: WikiSearchMode,
        query: String,
        source_kind: Option<String>,
        hide_vaulted: bool,
        reply: oneshot::Sender<WikiSearchResult>,
    },
    UpdateConfig(Box<AppConfig>),
    SetMainWindowBounds {
        bounds: [i32; 4],
        presentation: WindowPresentation,
        display_uuid: Option<String>,
    },
    SetInventorySource(InventorySource),
    SyncInventoryNow,
    HandleMissionEnded {
        mission_ended_at_ms: i64,
        mission_type: Option<String>,
        location: Option<String>,
    },
    HandleLoginCompleted,
    UpdateOverlayConfig(Box<OverlayConfig>),
    UpdateWorkspaces(Box<WorkspacesConfig>),
    ToggleDailyPin {
        key: String,
        checked: bool,
    },
    SetDailyCount {
        id: String,
        period_key: Option<String>,
        count: u32,
    },
    ToggleDailyHidden {
        id: String,
    },
    SetDailyPeriod {
        id: String,
        period: ChecklistUserPeriod,
    },
    SetDailyTarget {
        id: String,
        target: u32,
    },
    AddCustomDaily {
        label: String,
        period: ChecklistUserPeriod,
    },
    RemoveCustomDaily {
        id: String,
    },
    ResetDailyCustomization,
    ToggleDailySectionCollapsed {
        section: String,
    },
    ToggleArbiFavorite {
        node_id: String,
    },
    SaveWikiSearch {
        query: String,
    },
    ImportInventoryRaw {
        bytes: Vec<u8>,
        is_alecaframe: bool,
        source: String,
        force_rebind: bool,
        reply: oneshot::Sender<Result<usize, String>>,
    },
    RecordPostEomHeapSnapshot {
        raw_json: Vec<u8>,
        mission_ended_at_ms: i64,
        mission_type: Option<String>,
        location: Option<String>,
        reply: oneshot::Sender<Result<Option<MissionRun>, String>>,
    },
    SetMarketSession {
        authenticated: bool,
        market_slug: Option<String>,
        presence: Option<PresenceHold>,
        my_orders: Vec<MyMarketOrder>,
        my_riven_contracts: Vec<MyRivenContract>,
    },
    RecordCompletedTrade {
        trade: Box<TradeRecord>,
        reply: oneshot::Sender<Result<Option<TradeOrderMatch>, String>>,
    },
    StageBulkSellBatch {
        batch_id: String,
        created_at_ms: i64,
        intents: Vec<BulkSellIntent>,
        reply: oneshot::Sender<Result<usize, String>>,
    },
    ReconcileBulkSellIntents {
        remote_orders: Vec<MyMarketOrder>,
        reply: oneshot::Sender<Result<(usize, usize), String>>,
    },
    UpsertMarketAlertRule(MarketAlertRule),
    TriggerOverlayScan {
        role: OverlayRole,
        reply: oneshot::Sender<Option<warmon_domain::PendingCaptureRequest>>,
    },
    CompleteOverlayCapture {
        role: OverlayRole,
        generation: u64,
        summary: String,
        reply: oneshot::Sender<OverlaySnapshot>,
    },
    ToggleOverlayInteractive,
    TriggerOverlayPlusRep {
        reply: oneshot::Sender<Option<String>>,
    },
    HandleKimEvent(KimTelemetryEvent),
    KimAssetsLoaded {
        generation: u64,
        file_stem: String,
        en_dict: Option<Arc<HashMap<String, String>>>,
        graph: Option<Arc<KimDialogueGraph>>,
        error: Option<String>,
    },
    SetKimOptimizeMode(KimOptimizeMode),
    SetKimRomanceTarget {
        group: KimRomanceGroup,
        target: Option<String>,
    },
    ToggleKimFlagOverride {
        flag: String,
    },
    DismissKimOverlay,
    AutoHideKimOverlay {
        generation: u64,
    },
    PreviewKimOverlay {
        convo_id: Option<String>,
    },
    AppendNotification(NotificationLogEntry),
    MarkAllNotificationsRead,
    EnsureIcons(Vec<String>),
    SetQuickSnoozeMinutes(Option<u64>),
    SetWorldPollingActive(bool),
    RefreshProfile,
    ToggleMasteryPlanPin {
        internal_path: String,
        keep_if_mastered: bool,
    },
    UnpinMasteryPlanItems(Vec<String>),
    RestoreMasteryPlanPins(Vec<String>),
    SaveMasteryUiPrefs(MasteryUiPrefs),
    HydrateMasteryPrices(Vec<String>),
    Shutdown,
}

/// Discrete events pushed from `warmon-app` to the UI via a bounded `async-channel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    FocusMainWindow,
    TriggerReceived(TriggerAction),
    Toast { title: String, body: String },
}

/// Coalesced per-slice snapshot update bridged from `warmon-app` (Tokio) to `warmon-ui` (`smol`).
#[derive(Debug, Clone)]
pub enum SliceUpdate {
    Inventory(Arc<InventoryState>),
    Market(Arc<MarketState>),
    World(Arc<WorldState>),
    Telemetry(Arc<TelemetryState>),
    Runs(Arc<RunsState>),
    Catalog(Arc<CatalogState>),
    Alerts(Arc<AlertsState>),
    Config(Arc<ConfigState>),
}

/// All 8 per-domain `tokio::sync::watch` receivers exposed on `AppHandle` (`ADR-0006`).
#[derive(Clone)]
pub struct SliceWatches {
    pub inventory: watch::Receiver<Arc<InventoryState>>,
    pub market: watch::Receiver<Arc<MarketState>>,
    pub world: watch::Receiver<Arc<WorldState>>,
    pub telemetry: watch::Receiver<Arc<TelemetryState>>,
    pub runs: watch::Receiver<Arc<RunsState>>,
    pub catalog: watch::Receiver<Arc<CatalogState>>,
    pub alerts: watch::Receiver<Arc<AlertsState>>,
    pub config: watch::Receiver<Arc<ConfigState>>,
}

/// Narrow 3-primitive Tokio-to-GPUI bridge (`ADR-0001`).
pub struct AppHandle {
    runtime: Arc<tokio::runtime::Runtime>,
    cmd_tx: mpsc::UnboundedSender<AppCommand>,
    config_tx: mpsc::UnboundedSender<config_worker::ConfigCommand>,
    icon_tx: mpsc::UnboundedSender<Vec<String>>,
    kim_tx: mpsc::UnboundedSender<kim_worker::KimWorkerCommand>,
    cache_db: Arc<CacheDb>,
    status_rx: watch::Receiver<Arc<AppStatusSnapshot>>,
    slices: SliceWatches,
    events_rx: async_channel::Receiver<AppEvent>,
    _ipc_guard: Option<IpcServerGuard>,
}

impl AppHandle {
    /// Boot the headless runtime without acquiring an OS single-instance lock (for headless tests).
    pub fn boot_headless(config: &AppBootConfig) -> Result<Self, AppError> {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(4)
                .enable_all()
                .thread_name("warmon-tokio")
                .build()
                .map_err(|e| AppError::Runtime(e.to_string()))?,
        );
        Self::boot_with_runtime(config, runtime, None, None, false)
    }

    /// Boot the application runtime with profile-scoped single-instance IPC locking.
    ///
    /// Returns `Ok(None)` if another instance already owns `config.data_dir` and has been focused.
    pub fn boot_single_instance(config: &AppBootConfig) -> Result<Option<Self>, AppError> {
        let paths = DataPaths::new(&config.data_dir);
        paths.ensure_dirs()?;

        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(4)
                .enable_all()
                .thread_name("warmon-tokio")
                .build()
                .map_err(|e| AppError::Runtime(e.to_string()))?,
        );

        let acquisition =
            warmon_platform::ipc::acquire_single_instance(&config.data_dir, runtime.handle())?;
        match acquisition {
            SingleInstanceAcquisition::SecondaryFocused => Ok(None),
            SingleInstanceAcquisition::Primary { guard, rx } => {
                let handle = Self::boot_with_runtime(config, runtime, Some(guard), Some(rx), true)?;
                Ok(Some(handle))
            }
        }
    }

    fn boot_with_runtime(
        boot_cfg: &AppBootConfig,
        runtime: Arc<tokio::runtime::Runtime>,
        ipc_guard: Option<IpcServerGuard>,
        ipc_rx: Option<mpsc::UnboundedReceiver<IpcCommand>>,
        enable_live_loops: bool,
    ) -> Result<Self, AppError> {
        let paths = DataPaths::new(&boot_cfg.data_dir);
        paths.ensure_dirs()?;

        let user_db = Arc::new(UserDb::open(paths.user_db())?);
        let cache_db = Arc::new(CacheDb::open(paths.cache_db())?);

        // Load TOML configs (in `--safe-mode`, boot with clean defaults without overwriting files).
        let (mut app_cfg, mut overlay_cfg, workspaces_cfg) = if boot_cfg.safe_mode {
            (
                AppConfig::default(),
                OverlayConfig::default(),
                WorkspacesConfig::default(),
            )
        } else {
            let (c, _) = load_toml_or_default::<AppConfig>(&paths.config_toml())?;
            let (o, _) = load_toml_or_default::<OverlayConfig>(&paths.overlay_toml())?;
            let (w, _) = load_toml_or_default::<WorkspacesConfig>(&paths.workspaces_toml())?;
            (c, o, w)
        };
        app_cfg.migrate_legacy_kim_romance_target();
        overlay_cfg.ensure_all_roles();

        // Hydrate offline baseline seed immediately if `cache.db` was newly built/wiped.
        let hydrated_from_seed =
            cache_db.was_rebuilt() && hydrate_initial_seed(&paths, &cache_db, &user_db)?;

        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let now_ms = clock.now_ms();
        let scrubber = PrivacyScrubber::new(Vec::new(), Vec::new());
        let data_dir_display = scrubber.scrub(&boot_cfg.data_dir.to_string_lossy());

        let catalog_items = cache_db.load_catalog_items()?;
        let catalog_relics = cache_db.load_catalog_relics()?;
        let catalog_recipes = cache_db.load_catalog_recipes()?;
        let saved_wiki_searches = user_db
            .list_pins("wiki_saved_search")?
            .into_iter()
            .map(|(k, _, _)| k)
            .collect();

        let baro_visits = user_db.load_baro_visits()?;
        let baro_history = compute_baro_item_history(&baro_visits, now_ms as i64);
        let arbi_schedule = cache_db.load_arbi_schedule_range(0, i64::MAX)?;
        let favorite_arbi_nodes: BTreeSet<String> = user_db
            .list_pins("favorite_arbi_node")?
            .into_iter()
            .map(|(k, _, _)| k)
            .collect();
        let checked_dailies: BTreeSet<String> = user_db
            .list_pins("daily_checklist")?
            .into_iter()
            .map(|(k, _, _)| k)
            .collect();
        let dailies_state = load_dailies_state(&user_db);
        let mut initial_baseline: Option<NormalizedInventory> = None;
        let initial_raw_inv: Option<(serde_json::Value, u64)> = user_db
            .load_latest_raw_inventory_with_capture()
            .ok()
            .flatten()
            .and_then(|(bytes, sync_at_ms, captured_at_ms, _sha)| {
                if let Ok((_, normalized)) = decode_inventory_payload(&bytes, false) {
                    initial_baseline = Some(normalized);
                }
                let parsed = serde_json::from_slice::<serde_json::Value>(&bytes).ok()?;
                let freshness = if sync_at_ms > 0 {
                    sync_at_ms as u64
                } else {
                    captured_at_ms.max(0) as u64
                };
                Some((parsed, freshness))
            });
        let initial_snapshot = offline_world_state(now_ms);
        let initial_auto_dailies = evaluate_auto_dailies(
            initial_raw_inv.as_ref().map(|(v, _)| v),
            initial_raw_inv.as_ref().map(|(_, ts)| *ts),
            &initial_snapshot,
            now_ms,
        );

        let ocr_assets_ready = check_ocr_assets_present();
        let mut overlay_warnings = Vec::new();
        if !ocr_assets_ready {
            overlay_warnings.push(
                "OCR assets not staged locally — run `cargo xtask stage-assets` to enable ONNX OCR."
                    .to_owned(),
            );
        }

        let mastery_plan_pins: BTreeSet<String> = user_db
            .list_pins("mastery_plan")?
            .into_iter()
            .map(|(k, _, _)| k)
            .collect();
        let mastery_plan_keep_mastered: BTreeSet<String> = user_db
            .list_pins("mastery_plan_keep_mastered")?
            .into_iter()
            .map(|(k, _, _)| k)
            .collect();
        let mastery_prefs: MasteryUiPrefs = user_db
            .list_pins("mastery_ui_prefs")
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .and_then(|(_, payload, _)| payload)
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        let initial_personal_profile = user_db.load_personal_profile().ok().flatten();
        let initial_mastery_extras = initial_baseline
            .as_ref()
            .map_or_default(|b| b.mastery_extras.clone());
        let initial_account_binding = user_db.get_account_binding()?;
        let should_auto_refresh_profile = initial_account_binding.is_some()
            && initial_personal_profile
                .as_ref()
                .is_none_or(|p| (now_ms as i64).saturating_sub(p.synced_at_ms) > 6 * 3_600_000);

        let initial_inventory = Arc::new(InventoryState {
            account_binding: initial_account_binding,
            last_sync_ms: None,
            holdings: user_db.load_holdings()?,
            rivens: user_db.load_rivens()?,
            pending_recipes: user_db.load_pending_recipes()?,
            syndicates: user_db.load_syndicates()?,
            mastery_xp: user_db.load_mastery_xp()?,
            currencies: user_db.load_currencies()?,
            mastery_extras: initial_mastery_extras,
            personal_profile: initial_personal_profile,
            profile_refreshing: false,
            profile_last_error: None,
            mastery_plan_pins,
            mastery_plan_keep_mastered,
            mastery_prefs,
        });

        let initial_price_snapshots = cache_db
            .load_all_price_snapshots()
            .unwrap_or_default()
            .into_iter()
            .map(|snap| {
                (
                    (
                        snap.variant.market_slug.as_str().to_owned(),
                        snap.variant.mod_rank,
                        snap.variant.subtype.clone(),
                    ),
                    snap,
                )
            })
            .collect();

        let initial_market = Arc::new(MarketState {
            trades: user_db.load_trades()?,
            daily_wealth: user_db.load_daily_wealth()?,
            incomplete_bulk_intents: user_db.load_incomplete_bulk_sell_intents()?.len(),
            price_snapshots: Arc::new(initial_price_snapshots),
            ..Default::default()
        });

        let initial_world = Arc::new(WorldState {
            snapshot: initial_snapshot,
            arbi_schedule,
            favorite_arbi_nodes,
            baro_history,
            checked_dailies,
            dailies: dailies_state,
            auto_dailies: initial_auto_dailies,
        });

        let initial_kim_account = initial_raw_inv
            .as_ref()
            .map_or_default(|(v, _)| extract_kim_account_state(v));
        let initial_telemetry = Arc::new(TelemetryState {
            telemetry_health: TelemetryHealth {
                game_running: false,
                game_pid: None,
                real_time_status: "IdleGameClosed".to_owned(),
                memory_read_status: "OptedOut".to_owned(),
                ee_log_path: app_cfg.ee_log_override.clone(),
            },
            network_health: NetworkHealth::default(),
            overlay_health: OverlayHealth {
                presentation_tier: default_presentation_tier().to_owned(),
                capture_transport: default_capture_transport().to_owned(),
                hotkey_backend: default_hotkey_backend().to_owned(),
                ocr_assets_ready,
                warnings: overlay_warnings,
            },
            overlay_snapshot: OverlaySnapshot::default(),
            kim_overlay: KimOverlayState {
                visible: false,
                solution: None,
                account_synced: initial_kim_account.is_synced(),
                account_character_count: initial_kim_account.characters.len(),
            },
            last_trigger: None,
        });

        let initial_runs = Arc::new(RunsState {
            mission_runs: user_db.load_mission_runs()?,
        });

        let icon_dir = paths.icon_cache_dir();
        let initial_icon_paths = preload_cached_icon_paths(&cache_db, &icon_dir);
        let ui_icons_dir = icon_dir.join("ui");
        let mut initial_ui_icons = HashMap::new();
        for &(stem, _) in OFFICIAL_WARFRAME_UI_ICONS {
            for ext in ["png", "webp", "jpg", "gif"] {
                let candidate = ui_icons_dir.join(format!("{stem}.{ext}"));
                if candidate.exists() {
                    initial_ui_icons.insert(stem.to_owned(), candidate);
                    break;
                }
            }
        }
        let missing_ui_icons: Vec<(&'static str, &'static str)> = OFFICIAL_WARFRAME_UI_ICONS
            .iter()
            .copied()
            .filter(|(stem, _)| !initial_ui_icons.contains_key(*stem))
            .collect();
        let initial_textured_count = catalog_items
            .iter()
            .filter(|i| i.texture_path.as_deref().is_some_and(|s| !s.is_empty()))
            .count();
        let initial_catalog_index = CatalogState::build_index(&catalog_items);
        let initial_recipe_index = CatalogState::build_recipe_index(&catalog_recipes);
        let initial_catalog = Arc::new(CatalogState {
            item_count: catalog_items.len(),
            relic_count: catalog_relics.len(),
            recipe_count: catalog_recipes.len(),
            hydrated_from_seed,
            syncing: false,
            items: Arc::new(catalog_items),
            items_by_path: Arc::new(initial_catalog_index),
            icon_paths: initial_icon_paths,
            icon_path_revisions: HashMap::new(),
            ui_icons: initial_ui_icons,
            relics: Arc::new(catalog_relics),
            recipes: Arc::new(catalog_recipes),
            recipes_by_path: Arc::new(initial_recipe_index),
            saved_wiki_searches,
        });

        let notif_log = user_db.list_notifications()?;
        let unread_count = notif_log.iter().filter(|n| !n.read).count();
        let initial_alerts = Arc::new(AlertsState {
            rules: user_db.list_market_alert_rules()?,
            hits: Vec::new(),
            notification_log: notif_log,
            unread_count,
            health: NotificationHealth {
                native_backend: if cfg!(windows) {
                    "WinRT (WarMon.Desktop)".to_owned()
                } else {
                    "D-Bus org.freedesktop.Notifications".to_owned()
                },
                audio_backend: "rodio (lazy)".to_owned(),
                keyring_status: "Ready".to_owned(),
                active_gate_state: "Active".to_owned(),
                webhook_queue_depth: 0,
            },
        });

        let initial_config = Arc::new(ConfigState {
            safe_mode: boot_cfg.safe_mode,
            data_dir_display: data_dir_display.clone(),
            config: app_cfg,
            overlay: overlay_cfg,
            workspaces: workspaces_cfg,
        });

        let initial_status = Arc::new(AppStatusSnapshot {
            data_dir: data_dir_display,
            safe_mode: boot_cfg.safe_mode,
            network_health: NetworkHealth::default(),
            last_trigger: None,
        });

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<AppCommand>();
        let (icon_tx, icon_rx) = mpsc::unbounded_channel::<Vec<String>>();
        let (status_tx, status_rx) = watch::channel(initial_status);
        let (inv_tx, inv_rx) = watch::channel(initial_inventory);
        let (mkt_tx, mkt_rx) = watch::channel(initial_market);
        let (world_tx, world_rx) = watch::channel(initial_world);
        let (tel_tx, tel_rx) = watch::channel(initial_telemetry);
        let (runs_tx, runs_rx) = watch::channel(initial_runs);
        let (cat_tx, cat_rx) = watch::channel(initial_catalog);
        let (alerts_tx, alerts_rx) = watch::channel(initial_alerts);
        let (cfg_tx, cfg_rx) = watch::channel(initial_config);
        let (events_tx, events_rx) = async_channel::bounded::<AppEvent>(128);

        let slices = SliceWatches {
            inventory: inv_rx,
            market: mkt_rx,
            world: world_rx,
            telemetry: tel_rx,
            runs: runs_rx,
            catalog: cat_rx,
            alerts: alerts_rx,
            config: cfg_rx,
        };

        // Forward incoming profile-scoped IPC commands into the orchestrator & event bus.
        if let Some(mut ipc_rx) = ipc_rx {
            let events_tx_ipc = events_tx.clone();
            let cmd_tx_ipc = cmd_tx.clone();
            runtime.spawn(async move {
                while let Some(ipc_cmd) = ipc_rx.recv().await {
                    match ipc_cmd {
                        IpcCommand::Focus => {
                            let _ = events_tx_ipc.try_send(AppEvent::FocusMainWindow);
                        }
                        IpcCommand::Trigger(action) => {
                            let _ = cmd_tx_ipc.send(AppCommand::Trigger(action));
                        }
                    }
                }
            });
        }

        let safe_mode = boot_cfg.safe_mode;
        let world_client = WorldStateClient::with_defaults().ok();
        if let Some(ref wc) = world_client
            && let Ok(Some((ch_bytes, _))) = cache_db.load_cached_blob("export_challenges")
            && let Ok(Some((dict_bytes, _))) = cache_db.load_cached_blob("export_dict_en")
        {
            runtime.block_on(wc.seed_challenge_dict(&ch_bytes, &dict_bytes));
        }
        let catalog_client = CatalogSyncClient::with_defaults().ok();
        let icon_fetcher = IconFetcher::with_defaults().ok();
        let wf_api_client = WarframeApiClient::with_defaults().ok().map(Arc::new);
        let wfm_client = WfmClient::with_defaults().ok().map(Arc::new);
        let process_tracker: Arc<dyn GameProcessTracker> = default_process_tracker();
        let memory_reader: Arc<dyn GameMemoryReader> = default_memory_reader();
        let catalog_sync_up_to_date = cache_db
            .get_sync_meta(LIVE_CATALOG_SYNC_KEY)
            .ok()
            .flatten()
            .and_then(|m| m.version_hash)
            .as_deref()
            == Some(LIVE_CATALOG_SCHEMA_VER);
        let needs_live_catalog_hydration = cat_tx.borrow().item_count < 100
            || initial_textured_count < 500
            || !catalog_sync_up_to_date;

        let world_poll_refs = Arc::new(AtomicUsize::new(0));
        let world_last_degraded = Arc::new(AtomicBool::new(false));
        let last_world_refresh_ms = Arc::new(AtomicU64::new(0));

        // Dedicated low-latency KIM worker isolated from sequential HTTP/memory-scan commands.
        let initial_kim_account = initial_raw_inv
            .as_ref()
            .map_or_else(Default::default, |(v, _)| extract_kim_account_state(v));
        let (initial_kim_mode, initial_kim_romance_targets) = {
            let cfg_guard = cfg_tx.borrow();
            (
                cfg_guard.config.kim_optimize_mode,
                cfg_guard.config.kim_romance_targets.clone(),
            )
        };
        let initial_kim_queued_stems: Vec<String> = initial_kim_account
            .characters
            .iter()
            .filter(|(_, ch)| !ch.queued_dialogues.is_empty())
            .map(|(stem, _)| stem.clone())
            .collect();
        // Single ordered configuration persistence worker (`config.toml`, `overlay.toml`, `workspaces.toml`).
        let (config_tx, config_rx) = mpsc::unbounded_channel::<config_worker::ConfigCommand>();

        let kim_tx = kim_worker::spawn_kim_worker(
            runtime.handle(),
            kim_worker::KimWorkerDeps {
                initial_mode: initial_kim_mode,
                initial_romance_targets: initial_kim_romance_targets,
                initial_account: initial_kim_account,
                cache_db: Arc::clone(&cache_db),
                kim_client: KimClient::default(),
                cfg_tx: cfg_tx.clone(),
                config_tx: config_tx.clone(),
                tel_tx: tel_tx.clone(),
                clock: Arc::clone(&clock),
            },
        );
        config_worker::spawn_config_worker(
            runtime.handle(),
            config_rx,
            config_worker::ConfigWorkerDeps {
                cfg_tx: cfg_tx.clone(),
                kim_tx: kim_tx.clone(),
                events_tx: events_tx.clone(),
                paths: paths.clone(),
                safe_mode,
            },
        );

        if enable_live_loops {
            // Pre-warm cached `en.json` into RAM at boot (cache-only: zero network if unused) so
            // opening the first KIM conversation never waits on 4.5 MiB decompression + JSON parse.
            let _ = kim_tx.send(kim_worker::KimWorkerCommand::PrewarmAssets {
                file_stems: initial_kim_queued_stems,
                cache_only_dict: true,
            });
            let icon_dir_compact = paths.icon_cache_dir();
            runtime.spawn_blocking(move || {
                let n = compact_oversized_cached_icons(&icon_dir_compact);
                if n > 0 {
                    tracing::info!(compacted = n, "compacted oversized cached icons to <=128px");
                }
            });

            let cmd_tx_boot = cmd_tx.clone();
            runtime.spawn(async move {
                let _ = cmd_tx_boot.send(AppCommand::RefreshWorldState);
                let _ = cmd_tx_boot.send(AppCommand::SyncInventoryNow);
                if should_auto_refresh_profile {
                    let _ = cmd_tx_boot.send(AppCommand::RefreshProfile);
                }
                if needs_live_catalog_hydration {
                    let _ = cmd_tx_boot.send(AppCommand::RefreshCatalog);
                }
            });

            // Hydrate any missing official Warframe UI icons (currencies, relics, HUD nav,
            // polarities, planets) into `<data_dir>/cache/icons/ui/` and merge atomically into
            // `CatalogState` (already-cached icons are loaded synchronously above).
            if !missing_ui_icons.is_empty()
                && let Some(ref fetcher) = icon_fetcher
            {
                let fetcher = fetcher.clone();
                let cat_tx_ui = cat_tx.clone();
                let dir = ui_icons_dir.clone();
                runtime.spawn(async move {
                    let mut set = tokio::task::JoinSet::new();
                    for (stem, url) in missing_ui_icons {
                        let f = fetcher.clone();
                        let d = dir.clone();
                        set.spawn(async move {
                            let path = f.fetch_direct_url_cached(&d, stem, url).await;
                            (stem.to_owned(), path)
                        });
                    }
                    let mut fetched = Vec::new();
                    while let Some(joined) = set.join_next().await {
                        if let Ok((stem, Some(path))) = joined {
                            fetched.push((stem, path));
                        }
                    }
                    if !fetched.is_empty() {
                        cat_tx_ui.send_modify(|arc| {
                            let mut next_cat = (**arc).clone();
                            for (stem, path) in fetched {
                                next_cat.ui_icons.insert(stem, path);
                            }
                            *arc = Arc::new(next_cat);
                        });
                    }
                });
            }

            // Background process-presence, periodic World State refresh, and fallback inventory
            // sync ticker (every 5s).
            let cmd_tx_tick = cmd_tx.clone();
            let kim_tx_tick = kim_tx.clone();
            let tel_tx_tick = tel_tx.clone();
            let cfg_rx_tick = cfg_tx.subscribe();
            let world_rx_tick = world_tx.subscribe();
            let tracker_tick = Arc::clone(&process_tracker);
            let world_poll_refs_tick = Arc::clone(&world_poll_refs);
            let world_last_degraded_tick = Arc::clone(&world_last_degraded);
            let last_world_refresh_tick = Arc::clone(&last_world_refresh_ms);
            let clock_tick = Arc::clone(&clock);
            runtime.spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
                let mut last_pid: Option<u32> = None;
                let mut ticks_since_sync: u32 = 0;
                loop {
                    interval.tick().await;
                    if cmd_tx_tick.is_closed() {
                        break;
                    }
                    let tracker = Arc::clone(&tracker_tick);
                    let ee_override = cfg_rx_tick.borrow().config.ee_log_override.clone();
                    let (pid, ee_path) = tokio::task::spawn_blocking(move || {
                        let p = tracker.find_warframe_pid();
                        let log =
                            tracker.discover_ee_log_path(ee_override.as_deref().map(Path::new));
                        (p, log.map(|pb| pb.to_string_lossy().into_owned()))
                    })
                    .await
                    .unwrap_or((None, None));

                    let pid_changed = pid != last_pid;
                    let prev_session_ended = pid_changed && last_pid.is_some();
                    last_pid = pid;
                    if prev_session_ended {
                        let _ = kim_tx_tick.send(kim_worker::KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueClosed,
                        ));
                    }

                    let new_running = pid.is_some();
                    tel_tx_tick.send_if_modified(|cur| {
                        let next_rt = if !new_running {
                            "IdleGameClosed"
                        } else if cur.telemetry_health.real_time_status == "Active"
                            || cur.telemetry_health.real_time_status
                                == "UnavailableProtonLogMissing"
                            || cur.telemetry_health.real_time_status == "DisabledByConfig"
                        {
                            // Preserve real-time stream health published by the telemetry loop.
                            cur.telemetry_health.real_time_status.as_str()
                        } else {
                            "GameRunning"
                        };
                        if cur.telemetry_health.game_running == new_running
                            && cur.telemetry_health.game_pid == pid
                            && cur.telemetry_health.ee_log_path == ee_path
                            && cur.telemetry_health.real_time_status == next_rt
                        {
                            return false;
                        }
                        let mut next = (**cur).clone();
                        next.telemetry_health.game_running = new_running;
                        next.telemetry_health.game_pid = pid;
                        next.telemetry_health.ee_log_path.clone_from(&ee_path);
                        next_rt.clone_into(&mut next.telemetry_health.real_time_status);
                        *cur = Arc::new(next);
                        true
                    });

                    let src = cfg_rx_tick.borrow().config.inventory_source;
                    ticks_since_sync = ticks_since_sync.saturating_add(1);
                    if src != InventorySource::None
                        && ((pid_changed && pid.is_some()) || ticks_since_sync >= 120)
                    {
                        ticks_since_sync = 0;
                        let _ = cmd_tx_tick.send(AppCommand::SyncInventoryNow);
                    }

                    let now_u64 = clock_tick.now_ms();
                    let last_ws = last_world_refresh_tick.load(Ordering::Relaxed);
                    if last_ws > 0 {
                        let ws_snap = world_rx_tick.borrow().snapshot.clone();
                        let due = world_refresh_due(
                            now_u64.saturating_sub(last_ws),
                            world_poll_refs_tick.load(Ordering::Relaxed),
                            world_last_degraded_tick.load(Ordering::Relaxed),
                            &ws_snap,
                            now_u64,
                        );
                        if due {
                            // Stamp optimistically so we don't queue duplicates while a fetch is in flight.
                            last_world_refresh_tick.store(now_u64, Ordering::Relaxed);
                            let _ = cmd_tx_tick.send(AppCommand::RefreshWorldState);
                        }
                    }
                }
            });

            // Real-time `DebugStreamSource` (`PROTON_LOG=1` / Windows `DBWIN_BUFFER`) +
            // authoritative `EE.log` EOF tailer -> `TelemetryReducer` -> dedicated KIM worker
            // and post-EoM inventory sync (`04-inventory-and-telemetry.md §1 & §3`).
            spawn_telemetry_loop(
                runtime.handle(),
                TelemetryLoopDeps {
                    cmd_tx: cmd_tx.clone(),
                    kim_tx: kim_tx.clone(),
                    tel_tx: tel_tx.clone(),
                    cfg_rx: cfg_tx.subscribe(),
                    clock: Arc::clone(&clock),
                },
            );
        }

        // Dedicated item-icon hydration worker so `EnsureIcons` is never head-of-line blocked
        // behind startup `RefreshWorldState`, Wiki scrapes, `SyncInventoryNow`, or `RefreshCatalog`.
        spawn_icon_worker(
            runtime.handle(),
            icon_rx,
            IconWorkerDeps {
                cache_db: Arc::clone(&cache_db),
                cat_tx: cat_tx.clone(),
                icon_fetcher: icon_fetcher.clone(),
                icon_dir: icon_dir.clone(),
                clock: Arc::clone(&clock),
            },
        );

        // Core orchestrator loop.
        let icon_tx_orch = icon_tx.clone();
        let kim_tx_orch = kim_tx.clone();
        let config_tx_orch = config_tx.clone();
        let cache_db_orch = Arc::clone(&cache_db);
        runtime.spawn(async move {
            let cache_db = cache_db_orch;
            let mut latest_baseline: Option<NormalizedInventory> = initial_baseline;
            let mut latest_raw_inv: Option<(serde_json::Value, u64)> = initial_raw_inv;
            let mut last_kim_inv_ts: Option<u64> = latest_raw_inv.as_ref().map(|(_, ts)| *ts);
            let mut cached_vendor_weapons: Option<Vec<VendorWeaponOffering>> = None;
            let mut overlay_orch = OverlayOrchestrator::new();
            // Strictly RAM-only PID-scoped Warframe auth token (never written to disk/keyring/logs).
            let mut cached_auth: Option<GameAuthToken> = None;
            let mut pending_approximate_mission: Option<PendingMissionMeta> = None;

            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    AppCommand::Trigger(action) => {
                        tracing::debug!(?action, "received trigger command");
                        status_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.last_trigger = Some(action);
                            *arc = Arc::new(next);
                        });

                        tel_tx.send_modify(|arc| {
                            let mut next_tel = (**arc).clone();
                            next_tel.last_trigger = Some(action);
                            *arc = Arc::new(next_tel);
                        });

                        if action == TriggerAction::FocusMainWindow {
                            let _ = events_tx.try_send(AppEvent::FocusMainWindow);
                        } else {
                            let _ = events_tx.try_send(AppEvent::TriggerReceived(action));
                        }
                    }
                    AppCommand::Ping { reply } => {
                        let (ftx, frx) = oneshot::channel();
                        if config_tx_orch
                            .send(config_worker::ConfigCommand::Flush(ftx))
                            .is_ok()
                        {
                            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), frx)
                                .await;
                        }
                        let _ = reply.send(true);
                    }
                    AppCommand::SetWorldPollingActive(active) => {
                        if active {
                            world_poll_refs.fetch_add(1, Ordering::Relaxed);
                        } else {
                            let mut cur = world_poll_refs.load(Ordering::Relaxed);
                            while cur > 0 {
                                match world_poll_refs.compare_exchange_weak(
                                    cur,
                                    cur - 1,
                                    Ordering::Relaxed,
                                    Ordering::Relaxed,
                                ) {
                                    Ok(_) => break,
                                    Err(next) => cur = next,
                                }
                            }
                        }
                    }
                    AppCommand::RefreshWorldState => {
                        if let Some(ref client) = world_client {
                            // Ensure challenge + dict metadata is cached in cache.db for offline starts.
                            if cache_db
                                .load_cached_blob("export_challenges")
                                .ok()
                                .flatten()
                                .is_none()
                                && let Ok((ch, dict)) = client.fetch_challenge_dict_raw("en").await
                            {
                                let now_i64 = clock.now_ms() as i64;
                                let _ = cache_db.save_cached_blob("export_challenges", &ch, now_i64);
                                let _ = cache_db.save_cached_blob("export_dict_en", &dict, now_i64);
                            }

                            match client.fetch().await {
                                Ok((mut snap, baro_visit)) => {
                                    // Enrich Baro, Varzia, Darvo, and 1999 Calendar reward names from catalog.
                                    {
                                        let cat = cat_tx.borrow();
                                        enrich_world_state_names(&mut snap, &cat);
                                    }

                                    // Best-effort Wiki Tenet/Coda element & % bonus scrape (once per session).
                                    if cached_vendor_weapons.is_none()
                                        && let Some(ref cat_client) = catalog_client
                                    {
                                        let mut weapons = Vec::new();
                                        if let Ok(raw) =
                                            cat_client.fetch_wiki_raw("Ergo_Glast").await
                                        {
                                            weapons.extend(parse_wiki_vendor_weapons(
                                                &raw,
                                                "Ergo Glast",
                                            ));
                                        }
                                        if let Ok(raw) =
                                            cat_client.fetch_wiki_raw("Eleanor_Nightingale").await
                                        {
                                            weapons.extend(parse_wiki_vendor_weapons(
                                                &raw,
                                                "Eleanor",
                                            ));
                                        }
                                        if !weapons.is_empty() {
                                            cached_vendor_weapons = Some(weapons);
                                        }
                                    }
                                    if let Some(ref weapons) = cached_vendor_weapons {
                                        snap.vendor_weapons = weapons.clone();
                                    }

                                    if let Some(visit) = baro_visit {
                                        let _ = user_db.upsert_baro_visits(&[visit]);
                                    }
                                    let baro_visits =
                                        user_db.load_baro_visits().unwrap_or_default();
                                    let now_u64 = clock.now_ms();
                                    let degraded = snap.source != "de-worldstate";
                                    world_last_degraded.store(degraded, Ordering::Relaxed);
                                    last_world_refresh_ms.store(now_u64, Ordering::Relaxed);
                                    let baro_history =
                                        compute_baro_item_history(&baro_visits, now_u64 as i64);
                                    let auto_dailies = evaluate_auto_dailies(
                                        latest_raw_inv.as_ref().map(|(v, _)| v),
                                        latest_raw_inv.as_ref().map(|(_, ts)| *ts),
                                        &snap,
                                        now_u64,
                                    );
                                    let live_ids = collect_live_dynamic_ids(&snap);
                                    let mut pruned_dailies: Option<DailiesTrackerState> = None;
                                    world_tx.send_modify(|arc| {
                                        let mut next = (**arc).clone();
                                        next.baro_history.clone_from(&baro_history);
                                        next.snapshot = snap.clone();
                                        next.auto_dailies = auto_dailies.clone();
                                        if next.dailies.prune_dynamic_progress(&live_ids) {
                                            pruned_dailies = Some(next.dailies.clone());
                                        }
                                        *arc = Arc::new(next);
                                    });
                                    if let Some(ref dailies) = pruned_dailies {
                                        persist_dailies_state(&user_db, dailies, now_u64 as i64);
                                    }

                                    tel_tx.send_modify(|arc| {
                                        let mut tel = (**arc).clone();
                                        tel.network_health.offline = false;
                                        *arc = Arc::new(tel);
                                    });
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "world state refresh failed");
                                    world_last_degraded.store(true, Ordering::Relaxed);
                                    last_world_refresh_ms.store(clock.now_ms(), Ordering::Relaxed);
                                    tel_tx.send_modify(|arc| {
                                        let mut tel = (**arc).clone();
                                        tel.network_health.offline = true;
                                        *arc = Arc::new(tel);
                                    });
                                }
                            }
                        }
                    }
                    AppCommand::RefreshCatalog => {
                        if let Some(ref client) = catalog_client {
                            cat_tx.send_modify(|arc| {
                                let mut start_cat = (**arc).clone();
                                start_cat.syncing = true;
                                *arc = Arc::new(start_cat);
                            });

                            let locale = cfg_tx.borrow().config.game_data_locale;
                            let outcome = client.fetch_full_live_catalog_checked(locale).await;
                            let fully_complete = outcome.is_fully_complete();
                            let policy = CatalogReplacePolicy {
                                replace_items: outcome.items_complete,
                                replace_recipes: outcome.recipes_complete,
                                replace_relics: outcome.relics_complete,
                                replace_drops: false,
                            };
                            if !fully_complete {
                                tracing::warn!(
                                    failed_sources = ?outcome.failed_sources,
                                    items_complete = outcome.items_complete,
                                    recipes_complete = outcome.recipes_complete,
                                    relics_complete = outcome.relics_complete,
                                    "partial live catalog sync; preserving existing cached tables and keeping retry eligible"
                                );
                            }

                            let mut hydrated_ok = false;
                            if !outcome.bundle.catalog_items.is_empty()
                                || !outcome.bundle.catalog_relics.is_empty()
                                || !outcome.bundle.arbi_schedule.is_empty()
                            {
                                let now_i64 = clock.now_ms() as i64;
                                let sync_meta = fully_complete.then(|| SyncMeta {
                                    source_key: LIVE_CATALOG_SYNC_KEY.to_owned(),
                                    etag: None,
                                    version_hash: Some(LIVE_CATALOG_SCHEMA_VER.to_owned()),
                                    last_fetched_at_ms: now_i64,
                                    expires_at_ms: None,
                                });
                                let db = Arc::clone(&cache_db);
                                let b = outcome.bundle.clone();
                                hydrated_ok = tokio::task::spawn_blocking(move || {
                                    db.hydrate_seed_bundle_with_policy(
                                        &b,
                                        policy,
                                        sync_meta.as_ref(),
                                    )
                                    .is_ok()
                                })
                                .await
                                .unwrap_or(false);
                            }

                            if hydrated_ok {
                                let db = Arc::clone(&cache_db);
                                if let Ok((items, relics, recipes, sched)) =
                                    tokio::task::spawn_blocking(move || {
                                        let items = db.load_catalog_items().unwrap_or_default();
                                        let relics = db.load_catalog_relics().unwrap_or_default();
                                        let recipes = db.load_catalog_recipes().unwrap_or_default();
                                        let sched = db
                                            .load_arbi_schedule_range(0, i64::MAX)
                                            .unwrap_or_default();
                                        (items, relics, recipes, sched)
                                    })
                                    .await
                                {
                                    let index = CatalogState::build_index(&items);
                                    let recipe_index = CatalogState::build_recipe_index(&recipes);
                                    let item_count = items.len();
                                    let relic_count = relics.len();
                                    let recipe_count = recipes.len();
                                    cat_tx.send_modify(|arc| {
                                        let mut next_cat = (**arc).clone();
                                        next_cat.item_count = item_count;
                                        next_cat.relic_count = relic_count;
                                        next_cat.recipe_count = recipe_count;
                                        next_cat.syncing = false;
                                        next_cat.items = Arc::new(items);
                                        next_cat.items_by_path = Arc::new(index);
                                        next_cat.relics = Arc::new(relics);
                                        next_cat.recipes = Arc::new(recipes);
                                        next_cat.recipes_by_path = Arc::new(recipe_index);
                                        *arc = Arc::new(next_cat);
                                    });

                                    if !sched.is_empty() {
                                        world_tx.send_modify(|arc| {
                                            let mut next_w = (**arc).clone();
                                            next_w.arbi_schedule = sched;
                                            *arc = Arc::new(next_w);
                                        });
                                    }

                                    let _ = events_tx.try_send(AppEvent::Toast {
                                        title: if fully_complete {
                                            "Catalog Synced".to_owned()
                                        } else {
                                            "Catalog Partially Synced".to_owned()
                                        },
                                        body: format!(
                                            "{item_count} items · {relic_count} relics · {recipe_count} recipes"
                                        ),
                                    });
                                }
                            } else {
                                cat_tx.send_modify(|arc| {
                                    let mut done_cat = (**arc).clone();
                                    done_cat.syncing = false;
                                    *arc = Arc::new(done_cat);
                                });
                            }

                            if hydrated_ok && fully_complete {
                                tel_tx.send_modify(|arc| {
                                    let mut tel = (**arc).clone();
                                    tel.network_health.last_catalog_sync_ms = Some(clock.now_ms());
                                    *arc = Arc::new(tel);
                                });
                            }

                            // Also refresh challenge & dictionary metadata for Nightwave / 1999 Calendar.
                            if let Some(ref wc) = world_client
                                && let Ok((ch, dict)) =
                                    wc.fetch_challenge_dict_raw(locale.de_code()).await
                            {
                                let now_i64 = clock.now_ms() as i64;
                                let _ = cache_db.save_cached_blob("export_challenges", &ch, now_i64);
                                let _ = cache_db.save_cached_blob("export_dict_en", &dict, now_i64);
                            }
                        }
                    }
                    AppCommand::SyncBaroHistory => {
                        if let Some(ref client) = catalog_client
                            && let Ok(raw) = client.fetch_wiki_raw("Baro_Ki'Teer/Trades").await
                        {
                            let parsed = parse_wiki_baro_trades(&raw);
                            if !parsed.is_empty() {
                                let _ = user_db.upsert_baro_visits(&parsed);
                                let all = user_db.load_baro_visits().unwrap_or_default();
                                let baro_history =
                                    compute_baro_item_history(&all, clock.now_ms() as i64);
                                world_tx.send_modify(|arc| {
                                    let mut next = (**arc).clone();
                                    next.baro_history.clone_from(&baro_history);
                                    *arc = Arc::new(next);
                                });
                            }
                        }
                    }
                    AppCommand::SearchWiki {
                        mode,
                        query,
                        source_kind,
                        hide_vaulted,
                        reply,
                    } => {
                        let cache = Arc::clone(&cache_db);
                        let res = tokio::task::spawn_blocking(move || {
                            execute_wiki_search(
                                &cache,
                                mode,
                                &query,
                                source_kind.as_deref(),
                                hide_vaulted,
                            )
                        })
                        .await
                        .unwrap_or_default();
                        let _ = reply.send(res);
                    }
                    AppCommand::UpdateConfig(new_cfg) => {
                        let _ =
                            config_tx_orch.send(config_worker::ConfigCommand::ReplaceAppConfig(new_cfg));
                    }
                    AppCommand::SetMainWindowBounds {
                        bounds,
                        presentation,
                        display_uuid,
                    } => {
                        let _ = config_tx_orch.send(
                            config_worker::ConfigCommand::SetMainWindowBounds {
                                bounds,
                                presentation,
                                display_uuid,
                            },
                        );
                    }
                    AppCommand::SetInventorySource(source) => {
                        let mut cfg_snap = cfg_tx.borrow().config.clone();
                        cfg_snap.inventory_source = source;
                        if source == InventorySource::None {
                            cached_auth = None;
                            pending_approximate_mission = None;
                            tel_tx.send_modify(|arc| {
                                let mut tel = (**arc).clone();
                                "OptedOut"
                                    .clone_into(&mut tel.telemetry_health.memory_read_status);
                                *arc = Arc::new(tel);
                            });
                        } else {
                            let outcome = perform_inventory_sync(
                                &cfg_snap,
                                &paths,
                                &user_db,
                                &process_tracker,
                                &memory_reader,
                                wf_api_client.as_deref(),
                                &mut cached_auth,
                                &mut latest_baseline,
                                &mut latest_raw_inv,
                                &mut pending_approximate_mission,
                                &inv_tx,
                                &world_tx,
                                &runs_tx,
                                &tel_tx,
                                clock.now_ms() as i64,
                            )
                            .await;
                            sync_kim_account_if_changed(
                                &kim_tx_orch,
                                latest_raw_inv.as_ref(),
                                &mut last_kim_inv_ts,
                            );
                            let _ = events_tx.try_send(AppEvent::Toast {
                                title: "Inventory Sync".to_owned(),
                                body: outcome,
                            });
                        }
                    }
                    AppCommand::SyncInventoryNow => {
                        let cfg_snap = cfg_tx.borrow().config.clone();
                        let outcome = perform_inventory_sync(
                            &cfg_snap,
                            &paths,
                            &user_db,
                            &process_tracker,
                            &memory_reader,
                            wf_api_client.as_deref(),
                            &mut cached_auth,
                            &mut latest_baseline,
                            &mut latest_raw_inv,
                            &mut pending_approximate_mission,
                            &inv_tx,
                            &world_tx,
                            &runs_tx,
                            &tel_tx,
                            clock.now_ms() as i64,
                        )
                        .await;
                        sync_kim_account_if_changed(
                            &kim_tx_orch,
                            latest_raw_inv.as_ref(),
                            &mut last_kim_inv_ts,
                        );
                        let _ = events_tx.try_send(AppEvent::Toast {
                            title: "Inventory Sync".to_owned(),
                            body: outcome,
                        });
                    }
                    AppCommand::HandleMissionEnded {
                        mission_ended_at_ms,
                        mission_type,
                        location,
                    } => {
                        let cfg_snap = cfg_tx.borrow().config.clone();
                        if cfg_snap.inventory_source == InventorySource::None {
                            continue;
                        }
                        let mut captured_via_heap = false;
                        if cfg_snap.inventory_source == InventorySource::LiveMemory
                            && cfg_snap.post_eom_heap_diff_enabled
                        {
                            let tracker = Arc::clone(&process_tracker);
                            let pid_opt =
                                tokio::task::spawn_blocking(move || tracker.find_warframe_pid())
                                    .await
                                    .ok()
                                    .flatten();
                            if let Some(pid) = pid_opt {
                                // Spec §1: up to 2 resident-only heap scans, 1 s apart (zero DE HTTP).
                                for attempt in 0..2 {
                                    if attempt > 0 {
                                        tokio::time::sleep(std::time::Duration::from_millis(
                                            POST_EOM_HEAP_RETRY_GAP_MS,
                                        ))
                                        .await;
                                    }
                                    let reader = Arc::clone(&memory_reader);
                                    let heap_bytes = tokio::task::spawn_blocking(move || {
                                        reader.read_resident_inventory(pid)
                                    })
                                    .await
                                    .ok()
                                    .and_then(Result::ok);
                                    if let Some(bytes) = heap_bytes
                                        && let Ok((raw_utf8, next_inv)) =
                                            decode_inventory_payload(&bytes, false)
                                        && is_fresher_inventory(
                                            latest_baseline.as_ref(),
                                            &next_inv,
                                            mission_ended_at_ms,
                                        )
                                    {
                                        let now = clock.now_ms() as i64;
                                        match apply_post_eom_inventory(
                                            &raw_utf8,
                                            next_inv,
                                            mission_ended_at_ms,
                                            mission_type.clone(),
                                            location.clone(),
                                            false,
                                            &user_db,
                                            &mut latest_baseline,
                                            &mut latest_raw_inv,
                                            &inv_tx,
                                            &world_tx,
                                            &runs_tx,
                                            now,
                                        ) {
                                            Ok(_) => {
                                                captured_via_heap = true;
                                                pending_approximate_mission = None;
                                                break;
                                            }
                                            Err(reason) => {
                                                tracing::warn!(
                                                    reason,
                                                    "rejected post-EoM heap snapshot; deferring attribution"
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if !captured_via_heap {
                            if cfg_snap.inventory_source == InventorySource::LiveMemory {
                                // Spec `04-inventory-and-telemetry.md §1`: Zero DE HTTP calls on EoM.
                                // Defer approximate attribution cleanly until the next regular inventory sync.
                                pending_approximate_mission = Some(PendingMissionMeta {
                                    mission_ended_at_ms,
                                    mission_type,
                                    location,
                                });
                            } else {
                                // Zero-HTTP local file sources (`InventoryFile` / `AlecaFrame`):
                                // check the local file immediately and keep pending if not yet updated.
                                let now = clock.now_ms() as i64;
                                match acquire_inventory_payload(
                                    &cfg_snap,
                                    &paths,
                                    &process_tracker,
                                    &memory_reader,
                                    None,
                                    &mut cached_auth,
                                    &tel_tx,
                                )
                                .await
                                {
                                    Ok(acquired) => {
                                        match decode_inventory_payload(
                                            &acquired.raw_bytes,
                                            acquired.is_alecaframe,
                                        ) {
                                            Ok((raw_utf8, next_inv)) => {
                                                if let Err(reason) = commit_and_publish_inventory(
                                                    &raw_utf8,
                                                    next_inv,
                                                    acquired.source_label,
                                                    acquired.fallback_account_id.as_deref(),
                                                    false,
                                                    false,
                                                    Some(PostEomValidation {
                                                        mission_ended_at_ms,
                                                        mission_type: mission_type.clone(),
                                                        location: location.clone(),
                                                        is_approximate: true,
                                                    }),
                                                    &user_db,
                                                    &mut latest_baseline,
                                                    &mut latest_raw_inv,
                                                    &inv_tx,
                                                    &world_tx,
                                                    Some(&runs_tx),
                                                    now,
                                                ) {
                                                    tracing::warn!(
                                                        reason,
                                                        "rejected fallback post-EoM file snapshot; deferring attribution"
                                                    );
                                                    pending_approximate_mission =
                                                        Some(PendingMissionMeta {
                                                            mission_ended_at_ms,
                                                            mission_type,
                                                            location,
                                                        });
                                                } else {
                                                    pending_approximate_mission = None;
                                                }
                                            }
                                            Err(err) => {
                                                tracing::warn!(
                                                    error = %err,
                                                    "fallback post-EoM file decode failed"
                                                );
                                                pending_approximate_mission =
                                                    Some(PendingMissionMeta {
                                                        mission_ended_at_ms,
                                                        mission_type,
                                                        location,
                                                    });
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        tracing::debug!(
                                            reason = %err,
                                            "fallback post-EoM file acquisition deferred"
                                        );
                                        pending_approximate_mission = Some(PendingMissionMeta {
                                            mission_ended_at_ms,
                                            mission_type,
                                            location,
                                        });
                                    }
                                }
                            }
                        }
                        sync_kim_account_if_changed(
                            &kim_tx_orch,
                            latest_raw_inv.as_ref(),
                            &mut last_kim_inv_ts,
                        );
                    }
                    AppCommand::HandleLoginCompleted => {
                        let cfg_snap = cfg_tx.borrow().config.clone();
                        if cfg_snap.inventory_source != InventorySource::None {
                            cached_auth = None;
                            let _outcome = perform_inventory_sync(
                                &cfg_snap,
                                &paths,
                                &user_db,
                                &process_tracker,
                                &memory_reader,
                                wf_api_client.as_deref(),
                                &mut cached_auth,
                                &mut latest_baseline,
                                &mut latest_raw_inv,
                                &mut pending_approximate_mission,
                                &inv_tx,
                                &world_tx,
                                &runs_tx,
                                &tel_tx,
                                clock.now_ms() as i64,
                            )
                            .await;
                            sync_kim_account_if_changed(
                                &kim_tx_orch,
                                latest_raw_inv.as_ref(),
                                &mut last_kim_inv_ts,
                            );
                        }
                    }
                    AppCommand::UpdateOverlayConfig(new_ov) => {
                        let _ = config_tx_orch
                            .send(config_worker::ConfigCommand::UpdateOverlayConfig(new_ov));
                    }
                    AppCommand::UpdateWorkspaces(new_ws) => {
                        let _ = config_tx_orch
                            .send(config_worker::ConfigCommand::UpdateWorkspaces(new_ws));
                    }
                    AppCommand::ToggleDailyPin { key, checked } => {
                        if checked {
                            let _ = user_db.upsert_pin(
                                "daily_checklist",
                                &key,
                                None,
                                clock.now_ms() as i64,
                            );
                        } else {
                            let _ = user_db.delete_pin("daily_checklist", &key);
                        }
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            if checked {
                                next.checked_dailies.insert(key.clone());
                            } else {
                                next.checked_dailies.remove(&key);
                            }
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::SetDailyCount {
                        id,
                        period_key,
                        count,
                    } => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.set_count(&id, period_key.as_deref(), count);
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::ToggleDailyHidden { id } => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.toggle_hidden(&id);
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::SetDailyPeriod { id, period } => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.set_period(&id, period);
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::SetDailyTarget { id, target } => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.set_target(&id, target);
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::AddCustomDaily { label, period } => {
                        let mut updated = None;
                        world_tx.send_if_modified(|arc| {
                            let mut next = (**arc).clone();
                            if next.dailies.add_custom(&label, period) {
                                updated = Some(next.dailies.clone());
                                *arc = Arc::new(next);
                                true
                            } else {
                                false
                            }
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::RemoveCustomDaily { id } => {
                        let mut updated = None;
                        world_tx.send_if_modified(|arc| {
                            let mut next = (**arc).clone();
                            if next.dailies.remove_custom(&id) {
                                updated = Some(next.dailies.clone());
                                *arc = Arc::new(next);
                                true
                            } else {
                                false
                            }
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::ResetDailyCustomization => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.reset_customization();
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::ToggleDailySectionCollapsed { section } => {
                        let mut updated = None;
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.dailies.toggle_collapsed(&section);
                            updated = Some(next.dailies.clone());
                            *arc = Arc::new(next);
                        });
                        if let Some(ref dailies) = updated {
                            persist_dailies_state(&user_db, dailies, clock.now_ms() as i64);
                        }
                    }
                    AppCommand::ToggleArbiFavorite { node_id } => {
                        let already = world_tx.borrow().favorite_arbi_nodes.contains(&node_id);
                        if already {
                            let _ = user_db.delete_pin("favorite_arbi_node", &node_id);
                        } else {
                            let _ = user_db.upsert_pin(
                                "favorite_arbi_node",
                                &node_id,
                                None,
                                clock.now_ms() as i64,
                            );
                        }
                        world_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            if already {
                                next.favorite_arbi_nodes.remove(&node_id);
                            } else {
                                next.favorite_arbi_nodes.insert(node_id.clone());
                            }
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::SaveWikiSearch { query } => {
                        let trimmed = query.trim().to_owned();
                        if !trimmed.is_empty() {
                            let _ = user_db.upsert_pin(
                                "wiki_saved_search",
                                &trimmed,
                                None,
                                clock.now_ms() as i64,
                            );
                            cat_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                if !next.saved_wiki_searches.contains(&trimmed) {
                                    next.saved_wiki_searches.insert(0, trimmed);
                                }
                                *arc = Arc::new(next);
                            });
                        }
                    }
                    AppCommand::ImportInventoryRaw {
                        bytes,
                        is_alecaframe,
                        source,
                        force_rebind,
                        reply,
                    } => {
                        let res = match decode_inventory_payload(&bytes, is_alecaframe) {
                            Err(e) => Err(e.to_string()),
                            Ok((raw_utf8, normalized)) => {
                                let now = clock.now_ms() as i64;
                                let count = normalized.holdings.len();
                                match commit_and_publish_inventory(
                                    &raw_utf8,
                                    normalized,
                                    &source,
                                    None,
                                    force_rebind,
                                    force_rebind,
                                    None,
                                    &user_db,
                                    &mut latest_baseline,
                                    &mut latest_raw_inv,
                                    &inv_tx,
                                    &world_tx,
                                    None,
                                    now,
                                ) {
                                    Ok(_) => {
                                        if force_rebind {
                                            pending_approximate_mission = None;
                                        }
                                        sync_kim_account_if_changed(
                                            &kim_tx_orch,
                                            latest_raw_inv.as_ref(),
                                            &mut last_kim_inv_ts,
                                        );
                                        Ok(count)
                                    }
                                    Err(err) => Err(err),
                                }
                            }
                        };
                        let _ = reply.send(res);
                    }
                    AppCommand::RecordPostEomHeapSnapshot {
                        raw_json,
                        mission_ended_at_ms,
                        mission_type,
                        location,
                        reply,
                    } => {
                        let res = match decode_inventory_payload(&raw_json, false) {
                            Err(e) => Err(e.to_string()),
                            Ok((raw_utf8, next_inv)) => {
                                let now = clock.now_ms() as i64;
                                let applied = apply_post_eom_inventory(
                                    &raw_utf8,
                                    next_inv,
                                    mission_ended_at_ms,
                                    mission_type,
                                    location,
                                    false,
                                    &user_db,
                                    &mut latest_baseline,
                                    &mut latest_raw_inv,
                                    &inv_tx,
                                    &world_tx,
                                    &runs_tx,
                                    now,
                                );
                                if applied.is_ok() {
                                    sync_kim_account_if_changed(
                                        &kim_tx_orch,
                                        latest_raw_inv.as_ref(),
                                        &mut last_kim_inv_ts,
                                    );
                                }
                                applied
                            }
                        };
                        let _ = reply.send(res);
                    }
                    AppCommand::SetMarketSession {
                        authenticated,
                        market_slug,
                        presence,
                        my_orders,
                        my_riven_contracts,
                    } => {
                        mkt_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.authenticated = authenticated;
                            next.market_slug = market_slug;
                            next.presence = presence;
                            next.my_orders = my_orders;
                            next.my_riven_contracts = my_riven_contracts;
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::RecordCompletedTrade { trade, reply } => {
                        let res = if let Err(e) = user_db.insert_trade(&trade) {
                            Err(e.to_string())
                        } else {
                            let orders = mkt_tx.borrow().my_orders.clone();
                            let rivens = mkt_tx.borrow().my_riven_contracts.clone();
                            let matched = match_trade_to_orders(
                                &trade,
                                &orders,
                                &rivens,
                                clock.now_ms() as i64,
                            );
                            if let Some(ref m) = matched {
                                let _ = user_db.record_trade_order_match(m);
                            }
                            let loaded_trades = user_db.load_trades().ok();
                            mkt_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                if let Some(trades) = loaded_trades {
                                    next.trades = trades;
                                }
                                *arc = Arc::new(next);
                            });

                            let _ = overlay_orch.step(OverlayInput::EnqueueTradeNotification {
                                trade,
                                now_ms: clock.now_ms(),
                                ttl_ms: 12_000,
                            });
                            let ov_snap = overlay_orch.snapshot();
                            tel_tx.send_modify(|arc| {
                                let mut tel = (**arc).clone();
                                tel.overlay_snapshot = ov_snap.clone();
                                *arc = Arc::new(tel);
                            });
                            Ok(matched)
                        };
                        let _ = reply.send(res);
                    }
                    AppCommand::StageBulkSellBatch {
                        batch_id,
                        created_at_ms,
                        intents,
                        reply,
                    } => {
                        let count = intents.len();
                        let res = user_db
                            .create_bulk_sell_batch(&batch_id, created_at_ms, &intents)
                            .map(|()| {
                                let incomplete = user_db
                                    .load_incomplete_bulk_sell_intents()
                                    .ok()
                                    .map(|v| v.len());
                                mkt_tx.send_modify(|arc| {
                                    let mut next = (**arc).clone();
                                    if let Some(n) = incomplete {
                                        next.incomplete_bulk_intents = n;
                                    }
                                    *arc = Arc::new(next);
                                });
                                count
                            })
                            .map_err(|e| e.to_string());
                        let _ = reply.send(res);
                    }
                    AppCommand::ReconcileBulkSellIntents {
                        remote_orders,
                        reply,
                    } => {
                        let now = clock.now_ms() as i64;
                        let res = user_db
                            .load_incomplete_bulk_sell_intents()
                            .map(|mut intents| {
                                let reconciled =
                                    reconcile_in_flight_intents(&mut intents, &remote_orders);
                                for intent in &intents {
                                    let _ = user_db.update_bulk_sell_intent_state(
                                        &intent.id,
                                        intent.state,
                                        intent.wfm_order_id.as_deref(),
                                        intent.error_text.as_deref(),
                                        now,
                                    );
                                }
                                let still_pending = user_db
                                    .load_incomplete_bulk_sell_intents()
                                    .map_or(0, |v| v.len());
                                mkt_tx.send_modify(|arc| {
                                    let mut next = (**arc).clone();
                                    next.my_orders.clone_from(&remote_orders);
                                    next.incomplete_bulk_intents = still_pending;
                                    *arc = Arc::new(next);
                                });
                                (reconciled, still_pending)
                            })
                            .map_err(|e| e.to_string());
                        let _ = reply.send(res);
                    }
                    AppCommand::UpsertMarketAlertRule(rule) => {
                        if user_db.upsert_market_alert_rule(&rule).is_ok() {
                            let loaded_rules = user_db.list_market_alert_rules().ok();
                            alerts_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                if let Some(ref rules) = loaded_rules {
                                    next.rules.clone_from(rules);
                                }
                                *arc = Arc::new(next);
                            });
                        }
                    }
                    AppCommand::TriggerOverlayScan { role, reply } => {
                        let effects = overlay_orch.step(OverlayInput::TriggerScan {
                            role,
                            now_ms: clock.now_ms(),
                        });
                        let req = effects.into_iter().find_map(|e| match e {
                            OverlayEffect::RequestCapture(r) => Some(r),
                            _ => None,
                        });
                        let ov_snap = overlay_orch.snapshot();
                        tel_tx.send_modify(|arc| {
                            let mut tel = (**arc).clone();
                            tel.overlay_snapshot = ov_snap.clone();
                            *arc = Arc::new(tel);
                        });
                        let _ = reply.send(req);
                    }
                    AppCommand::CompleteOverlayCapture {
                        role,
                        generation,
                        summary,
                        reply,
                    } => {
                        let _ = overlay_orch.step(OverlayInput::CaptureFrameReady {
                            role,
                            generation,
                            summary,
                        });
                        let snap = overlay_orch.snapshot();
                        tel_tx.send_modify(|arc| {
                            let mut tel = (**arc).clone();
                            tel.overlay_snapshot = snap.clone();
                            *arc = Arc::new(tel);
                        });
                        let _ = reply.send(snap);
                    }
                    AppCommand::ToggleOverlayInteractive => {
                        let _ = overlay_orch.step(OverlayInput::ToggleInteractiveUnlock {
                            now_ms: clock.now_ms(),
                        });
                        let ov_snap = overlay_orch.snapshot();
                        tel_tx.send_modify(|arc| {
                            let mut tel = (**arc).clone();
                            tel.overlay_snapshot = ov_snap.clone();
                            *arc = Arc::new(tel);
                        });
                    }
                    AppCommand::TriggerOverlayPlusRep { reply } => {
                        let effects = overlay_orch.step(OverlayInput::TriggerPlusRep {
                            now_ms: clock.now_ms(),
                        });
                        let msg = effects.into_iter().find_map(|e| match e {
                            OverlayEffect::CopyPlusRepToClipboard { message, .. } => Some(message),
                            _ => None,
                        });
                        let ov_snap = overlay_orch.snapshot();
                        tel_tx.send_modify(|arc| {
                            let mut tel = (**arc).clone();
                            tel.overlay_snapshot = ov_snap.clone();
                            *arc = Arc::new(tel);
                        });
                        let _ = reply.send(msg);
                    }
                    AppCommand::HandleKimEvent(ev) => {
                        let _ = kim_tx_orch.send(kim_worker::KimWorkerCommand::Telemetry(ev));
                    }
                    AppCommand::KimAssetsLoaded {
                        generation,
                        file_stem,
                        en_dict,
                        graph,
                        error,
                    } => {
                        let dict_requested = en_dict.is_some();
                        let (dict_error, graph_error) = match error {
                            Some(err) if en_dict.is_none() && graph.is_some() => (Some(err), None),
                            Some(err) => (None, Some(err)),
                            None => (None, None),
                        };
                        let _ = kim_tx_orch.send(kim_worker::KimWorkerCommand::AssetsLoaded {
                            generation: Some(generation),
                            file_stem: Some(file_stem),
                            dict_requested,
                            en_dict,
                            graph,
                            dict_error,
                            graph_error,
                        });
                    }
                    AppCommand::SetKimOptimizeMode(mode) => {
                        let _ =
                            kim_tx_orch.send(kim_worker::KimWorkerCommand::SetOptimizeMode(mode));
                    }
                    AppCommand::SetKimRomanceTarget { group, target } => {
                        let _ = kim_tx_orch.send(kim_worker::KimWorkerCommand::SetRomanceTarget {
                            group,
                            target,
                        });
                    }
                    AppCommand::ToggleKimFlagOverride { flag } => {
                        let _ = kim_tx_orch
                            .send(kim_worker::KimWorkerCommand::ToggleFlagOverride { flag });
                    }
                    AppCommand::DismissKimOverlay => {
                        let _ = kim_tx_orch.send(kim_worker::KimWorkerCommand::Dismiss);
                    }
                    AppCommand::AutoHideKimOverlay { generation } => {
                        let _ =
                            kim_tx_orch.send(kim_worker::KimWorkerCommand::AutoHide { generation });
                    }
                    AppCommand::PreviewKimOverlay { convo_id } => {
                        let _ = kim_tx_orch.send(kim_worker::KimWorkerCommand::Preview { convo_id });
                    }
                    AppCommand::AppendNotification(entry) => {
                        if user_db
                            .append_notification(
                                &entry.kind,
                                &entry.source,
                                &entry.title,
                                entry.body.as_deref(),
                                &entry.payload,
                                entry.created_at_ms,
                            )
                            .is_ok()
                        {
                            let log = user_db.list_notifications().unwrap_or_default();
                            let unread = log.iter().filter(|n| !n.read).count();
                            alerts_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                next.notification_log.clone_from(&log);
                                next.unread_count = unread;
                                *arc = Arc::new(next);
                            });
                        }
                    }
                    AppCommand::MarkAllNotificationsRead => {
                        let _ = user_db.mark_all_notifications_read();
                        let log = user_db.list_notifications().unwrap_or_default();
                        alerts_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.notification_log.clone_from(&log);
                            next.unread_count = 0;
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::EnsureIcons(keys) => {
                        let _ = icon_tx_orch.send(keys);
                    }
                    AppCommand::SetQuickSnoozeMinutes(mins) => {
                        let gate_state = mins.map_or_else(
                            || "Active".to_owned(),
                            |m| format!("Quick Snooze ({m}m)"),
                        );
                        alerts_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.health.active_gate_state.clone_from(&gate_state);
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::RefreshProfile => {
                        let acct = inv_tx
                            .borrow()
                            .account_binding
                            .as_ref()
                            .map(|b| b.account_id.clone());
                        let Some(account_id) = acct else {
                            inv_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                next.profile_refreshing = false;
                                next.profile_last_error = Some(
                                    "No account ID bound yet — sync or import inventory first."
                                        .to_owned(),
                                );
                                *arc = Arc::new(next);
                            });
                            continue;
                        };
                        let Some(api) = wf_api_client.clone() else {
                            continue;
                        };
                        if inv_tx.borrow().profile_refreshing {
                            continue;
                        }
                        inv_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.profile_refreshing = true;
                            next.profile_last_error = None;
                            *arc = Arc::new(next);
                        });
                        let inv_tx_p = inv_tx.clone();
                        let user_db_p = Arc::clone(&user_db);
                        let clock_p = Arc::clone(&clock);
                        tokio::spawn(async move {
                            let now = clock_p.now_ms() as i64;
                            match api.fetch_profile_viewing_data(&account_id).await {
                                Ok(raw) => match parse_personal_profile_json(&account_id, &raw, now) {
                                    Ok(summary) => {
                                        let _ = user_db_p.save_personal_profile(&summary, Some(&raw));
                                        inv_tx_p.send_modify(|arc| {
                                            let mut next = (**arc).clone();
                                            next.personal_profile = Some(summary.clone());
                                            next.profile_refreshing = false;
                                            next.profile_last_error = None;
                                            *arc = Arc::new(next);
                                        });
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "failed to parse Personal Profile");
                                        inv_tx_p.send_modify(|arc| {
                                            let mut next = (**arc).clone();
                                            next.profile_refreshing = false;
                                            next.profile_last_error = Some(err.to_string());
                                            *arc = Arc::new(next);
                                        });
                                    }
                                },
                                Err(err) => {
                                    tracing::warn!(%err, "failed to fetch Personal Profile");
                                    inv_tx_p.send_modify(|arc| {
                                        let mut next = (**arc).clone();
                                        next.profile_refreshing = false;
                                        next.profile_last_error = Some(err.to_string());
                                        *arc = Arc::new(next);
                                    });
                                }
                            }
                        });
                    }
                    AppCommand::ToggleMasteryPlanPin {
                        internal_path,
                        keep_if_mastered,
                    } => {
                        let now = clock.now_ms() as i64;
                        let already_pinned =
                            inv_tx.borrow().mastery_plan_pins.contains(&internal_path);
                        if already_pinned {
                            let _ = user_db.delete_pin("mastery_plan", &internal_path);
                            let _ =
                                user_db.delete_pin("mastery_plan_keep_mastered", &internal_path);
                        } else {
                            let _ = user_db.upsert_pin("mastery_plan", &internal_path, None, now);
                            if keep_if_mastered {
                                let _ = user_db.upsert_pin(
                                    "mastery_plan_keep_mastered",
                                    &internal_path,
                                    None,
                                    now,
                                );
                            }
                        }
                        inv_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            if already_pinned {
                                next.mastery_plan_pins.remove(&internal_path);
                                next.mastery_plan_keep_mastered.remove(&internal_path);
                            } else {
                                next.mastery_plan_pins.insert(internal_path.clone());
                                if keep_if_mastered {
                                    next.mastery_plan_keep_mastered.insert(internal_path);
                                }
                            }
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::UnpinMasteryPlanItems(paths) => {
                        if !paths.is_empty() {
                            for p in &paths {
                                let _ = user_db.delete_pin("mastery_plan", p);
                            }
                            inv_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                for p in &paths {
                                    next.mastery_plan_pins.remove(p);
                                }
                                *arc = Arc::new(next);
                            });
                        }
                    }
                    AppCommand::RestoreMasteryPlanPins(paths) => {
                        if !paths.is_empty() {
                            let now = clock.now_ms() as i64;
                            for p in &paths {
                                let _ = user_db.upsert_pin("mastery_plan", p, None, now);
                                let _ =
                                    user_db.upsert_pin("mastery_plan_keep_mastered", p, None, now);
                            }
                            inv_tx.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                for p in paths {
                                    next.mastery_plan_pins.insert(p.clone());
                                    next.mastery_plan_keep_mastered.insert(p);
                                }
                                *arc = Arc::new(next);
                            });
                        }
                    }
                    AppCommand::SaveMasteryUiPrefs(prefs) => {
                        if let Ok(json) = serde_json::to_string(&prefs) {
                            let _ = user_db.upsert_pin(
                                "mastery_ui_prefs",
                                "default",
                                Some(&json),
                                clock.now_ms() as i64,
                            );
                        }
                        inv_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.mastery_prefs = prefs.clone();
                            *arc = Arc::new(next);
                        });
                    }
                    AppCommand::HydrateMasteryPrices(slugs) => {
                        let Some(client) = wfm_client.clone() else {
                            continue;
                        };
                        if mkt_tx.borrow().hydrating_prices {
                            continue;
                        }
                        let mut unique: Vec<String> = Vec::new();
                        let mut seen = HashSet::new();
                        for s in slugs {
                            if !s.is_empty() && seen.insert(s.clone()) {
                                unique.push(s);
                                if unique.len() >= 60 {
                                    break;
                                }
                            }
                        }
                        if unique.is_empty() {
                            continue;
                        }
                        let total = unique.len();
                        mkt_tx.send_modify(|arc| {
                            let mut next = (**arc).clone();
                            next.hydrating_prices = true;
                            next.hydrating_prices_done = 0;
                            next.hydrating_prices_total = total;
                            *arc = Arc::new(next);
                        });
                        let market_tx_h = mkt_tx.clone();
                        let cache_db_h = Arc::clone(&cache_db);
                        tokio::spawn(async move {
                            const MARKET_HYDRATE_CONCURRENCY: usize = 3;
                            const MARKET_FLUSH_BATCH_SIZE: usize = 6;
                            let sem = Arc::new(tokio::sync::Semaphore::new(
                                MARKET_HYDRATE_CONCURRENCY,
                            ));
                            let mut set = tokio::task::JoinSet::new();
                            for slug_raw in unique {
                                let c = Arc::clone(&client);
                                let permit_sem = Arc::clone(&sem);
                                set.spawn(async move {
                                    let Ok(_permit) = permit_sem.acquire_owned().await else {
                                        return None;
                                    };
                                    let Ok(slug) = MarketSlug::new(&slug_raw) else {
                                        return None;
                                    };
                                    let variant = MarketVariant::new(slug, None, None);
                                    match c
                                        .fetch_top_orders(
                                            &variant,
                                            RequestPriority::P2BackgroundTrickle,
                                        )
                                        .await
                                    {
                                        Ok(snap) => Some(snap),
                                        Err(err) => {
                                            tracing::debug!(slug = %slug_raw, %err, "mastery price hydration skipped");
                                            None
                                        }
                                    }
                                });
                            }

                            let mut done = 0usize;
                            let mut pending_snaps: Vec<warmon_domain::PriceSnapshot> = Vec::new();
                            let flush_interval = std::time::Duration::from_millis(250);
                            let mut last_flush = tokio::time::Instant::now();

                            let flush_batch = |db: &Arc<CacheDb>,
                                               tx: &watch::Sender<Arc<MarketState>>,
                                               snaps: Vec<warmon_domain::PriceSnapshot>,
                                               done_count: usize| {
                                let db_c = Arc::clone(db);
                                let tx_c = tx.clone();
                                async move {
                                    if !snaps.is_empty() {
                                        let db_snaps = snaps.clone();
                                        let _ = tokio::task::spawn_blocking(move || {
                                            db_c.upsert_price_snapshots_batch(&db_snaps)
                                        })
                                        .await;
                                    }
                                    tx_c.send_modify(|arc| {
                                        let mut next = (**arc).clone();
                                        if !snaps.is_empty() {
                                            let mut map = (*next.price_snapshots).clone();
                                            for snap in snaps {
                                                map.insert(
                                                    (
                                                        snap.variant.market_slug.as_str().to_owned(),
                                                        snap.variant.mod_rank,
                                                        snap.variant.subtype.clone(),
                                                    ),
                                                    snap,
                                                );
                                            }
                                            next.price_snapshots = Arc::new(map);
                                        }
                                        next.hydrating_prices_done = done_count;
                                        *arc = Arc::new(next);
                                    });
                                }
                            };

                            loop {
                                let next_joined = if pending_snaps.is_empty() {
                                    set.join_next().await
                                } else {
                                    let rem = flush_interval.saturating_sub(last_flush.elapsed());
                                    tokio::select! {
                                        res = set.join_next() => res,
                                        () = tokio::time::sleep(rem) => {
                                            let batch = std::mem::take(&mut pending_snaps);
                                            flush_batch(&cache_db_h, &market_tx_h, batch, done).await;
                                            last_flush = tokio::time::Instant::now();
                                            continue;
                                        }
                                    }
                                };
                                let Some(joined) = next_joined else {
                                    break;
                                };
                                done += 1;
                                if let Ok(Some(snap)) = joined {
                                    pending_snaps.push(snap);
                                }
                                if pending_snaps.len() >= MARKET_FLUSH_BATCH_SIZE {
                                    let batch = std::mem::take(&mut pending_snaps);
                                    flush_batch(&cache_db_h, &market_tx_h, batch, done).await;
                                    last_flush = tokio::time::Instant::now();
                                }
                            }

                            if !pending_snaps.is_empty() || done > 0 {
                                let batch = std::mem::take(&mut pending_snaps);
                                flush_batch(&cache_db_h, &market_tx_h, batch, done).await;
                            }
                            market_tx_h.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                next.hydrating_prices = false;
                                *arc = Arc::new(next);
                            });
                        });
                    }
                    AppCommand::Shutdown => {
                        let (ftx, frx) = oneshot::channel();
                        if config_tx_orch
                            .send(config_worker::ConfigCommand::Flush(ftx))
                            .is_ok()
                        {
                            match tokio::time::timeout(std::time::Duration::from_secs(2), frx).await
                            {
                                Ok(Ok(Ok(()))) => {}
                                Ok(Ok(Err(err))) => {
                                    tracing::warn!(
                                        error = %err,
                                        "configuration persistence failed before shutdown"
                                    );
                                }
                                Ok(Err(_)) => {
                                    tracing::warn!(
                                        "configuration worker exited before shutdown flush"
                                    );
                                }
                                Err(_) => {
                                    tracing::warn!("configuration flush timed out during shutdown");
                                }
                            }
                        }
                        let _ = user_db.checkpoint_truncate();
                        break;
                    }
                }
            }
        });

        Ok(Self {
            runtime,
            cmd_tx,
            config_tx,
            icon_tx,
            kim_tx,
            cache_db,
            status_rx,
            slices,
            events_rx,
            _ipc_guard: ipc_guard,
        })
    }

    /// Primitive 1: Dispatch a typed intent into the background Tokio runtime.
    pub fn dispatch(&self, cmd: AppCommand) {
        match cmd {
            AppCommand::EnsureIcons(keys) => {
                let _ = self.icon_tx.send(keys);
            }
            AppCommand::UpdateConfig(new_cfg) => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::ReplaceAppConfig(new_cfg));
            }
            AppCommand::SetMainWindowBounds {
                bounds,
                presentation,
                display_uuid,
            } => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::SetMainWindowBounds {
                        bounds,
                        presentation,
                        display_uuid,
                    });
            }
            AppCommand::UpdateOverlayConfig(new_ov) => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::UpdateOverlayConfig(new_ov));
            }
            AppCommand::UpdateWorkspaces(new_ws) => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::UpdateWorkspaces(new_ws));
            }
            AppCommand::SetInventorySource(source) => {
                // Enqueue the config mutation directly to the ordered config worker so a shutdown
                // flush never overtakes an inventory-source change queued behind slow network work.
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::PatchAppConfig(Box::new(
                        move |cfg| cfg.inventory_source = source,
                    )));
                let _ = self.cmd_tx.send(AppCommand::SetInventorySource(source));
            }
            AppCommand::HandleKimEvent(ev) => {
                let _ = self
                    .kim_tx
                    .send(kim_worker::KimWorkerCommand::Telemetry(ev));
            }
            AppCommand::KimAssetsLoaded {
                generation,
                file_stem,
                en_dict,
                graph,
                error,
            } => {
                let dict_requested = en_dict.is_some();
                let (dict_error, graph_error) = match error {
                    Some(err) if en_dict.is_none() && graph.is_some() => (Some(err), None),
                    Some(err) => (None, Some(err)),
                    None => (None, None),
                };
                let _ = self
                    .kim_tx
                    .send(kim_worker::KimWorkerCommand::AssetsLoaded {
                        generation: Some(generation),
                        file_stem: Some(file_stem),
                        dict_requested,
                        en_dict,
                        graph,
                        dict_error,
                        graph_error,
                    });
            }
            AppCommand::SetKimOptimizeMode(mode) => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::SetKimOptimizeMode(mode));
            }
            AppCommand::SetKimRomanceTarget { group, target } => {
                let _ = self
                    .config_tx
                    .send(config_worker::ConfigCommand::SetKimRomanceTarget { group, target });
            }
            AppCommand::ToggleKimFlagOverride { flag } => {
                let _ = self
                    .kim_tx
                    .send(kim_worker::KimWorkerCommand::ToggleFlagOverride { flag });
            }
            AppCommand::DismissKimOverlay => {
                let _ = self.kim_tx.send(kim_worker::KimWorkerCommand::Dismiss);
            }
            AppCommand::AutoHideKimOverlay { generation } => {
                let _ = self
                    .kim_tx
                    .send(kim_worker::KimWorkerCommand::AutoHide { generation });
            }
            AppCommand::PreviewKimOverlay { convo_id } => {
                let _ = self
                    .kim_tx
                    .send(kim_worker::KimWorkerCommand::Preview { convo_id });
            }
            other => {
                let _ = self.cmd_tx.send(other);
            }
        }
    }

    /// Apply a field-level `AppConfig` patch sequentially through the single configuration writer
    /// so UI toggles never revert concurrent KIM or main-window-bounds updates.
    pub fn patch_config(&self, patch: impl FnOnce(&mut AppConfig) + Send + 'static) {
        let _ = self
            .config_tx
            .send(config_worker::ConfigCommand::PatchAppConfig(Box::new(
                patch,
            )));
    }

    /// Apply a field-level `OverlayConfig` patch sequentially through the single configuration
    /// writer so concurrent overlay edits never overwrite one another with stale snapshots.
    pub fn patch_overlay_config(&self, patch: impl FnOnce(&mut OverlayConfig) + Send + 'static) {
        let _ = self
            .config_tx
            .send(config_worker::ConfigCommand::PatchOverlayConfig(Box::new(
                patch,
            )));
    }

    /// Apply a field-level `WorkspacesConfig` patch sequentially through the single configuration
    /// writer so sidebar/workspace changes never clobber concurrent updates.
    pub fn patch_workspaces(&self, patch: impl FnOnce(&mut WorkspacesConfig) + Send + 'static) {
        let _ = self
            .config_tx
            .send(config_worker::ConfigCommand::PatchWorkspaces(Box::new(
                patch,
            )));
    }

    /// Asynchronously wait (bounded by `timeout`) for all pending configuration mutations to
    /// persist to disk without blocking the GPUI UI thread, surfacing any write or timeout error.
    pub fn flush_config_async(
        &self,
        timeout: std::time::Duration,
    ) -> async_channel::Receiver<Result<(), String>> {
        let (out_tx, out_rx) = async_channel::bounded(1);
        let (tx, rx) = oneshot::channel();
        if self
            .config_tx
            .send(config_worker::ConfigCommand::Flush(tx))
            .is_err()
        {
            let _ = out_tx.try_send(Err("configuration worker unavailable".to_owned()));
            return out_rx;
        }
        self.runtime.spawn(async move {
            let outcome = match tokio::time::timeout(timeout, rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err("configuration worker exited before flush".to_owned()),
                Err(_) => Err("configuration flush timed out".to_owned()),
            };
            let _ = out_tx.try_send(outcome);
        });
        out_rx
    }

    /// Synchronously wait (up to 2 s) for all pending configuration mutations to persist to disk,
    /// returning the actual persistence error if any write since the previous flush failed.
    pub fn flush_config_sync(&self) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        if self
            .config_tx
            .send(config_worker::ConfigCommand::Flush(tx))
            .is_err()
        {
            return Err("configuration worker unavailable".to_owned());
        }
        self.runtime.block_on(async move {
            match tokio::time::timeout(std::time::Duration::from_secs(2), rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err("configuration worker exited before flush".to_owned()),
                Err(_) => Err("configuration flush timed out".to_owned()),
            }
        })
    }

    /// Primitive 2a: Subscribe to all 8 domain slice snapshots.
    pub fn slices(&self) -> SliceWatches {
        self.slices.clone()
    }

    /// Primitive 2b: Bridge all 8 `tokio::sync::watch` slice streams into a single runtime-agnostic
    /// `async_channel::Receiver<SliceUpdate>` so `warmon-ui` stays 100% Tokio-free (`ADR-0001`).
    pub fn subscribe_slice_updates(&self) -> async_channel::Receiver<SliceUpdate> {
        let (tx, rx) = async_channel::bounded::<SliceUpdate>(128);
        let s = self.slices.clone();
        let rt = self.runtime.handle();
        spawn_watch_bridge(rt, s.inventory, tx.clone(), SliceUpdate::Inventory);
        spawn_watch_bridge(rt, s.market, tx.clone(), SliceUpdate::Market);
        spawn_watch_bridge(rt, s.world, tx.clone(), SliceUpdate::World);
        spawn_watch_bridge(rt, s.telemetry, tx.clone(), SliceUpdate::Telemetry);
        spawn_watch_bridge(rt, s.runs, tx.clone(), SliceUpdate::Runs);
        spawn_watch_bridge(rt, s.catalog, tx.clone(), SliceUpdate::Catalog);
        spawn_watch_bridge(rt, s.alerts, tx.clone(), SliceUpdate::Alerts);
        spawn_watch_bridge(rt, s.config, tx, SliceUpdate::Config);
        rx
    }

    /// Primitive 2c: Subscribe to lightweight legacy status snapshot.
    pub fn status_watch(&self) -> watch::Receiver<Arc<AppStatusSnapshot>> {
        self.status_rx.clone()
    }

    /// Primitive 3: Clone the bounded `AppEvent` receiver for GPUI foreground draining.
    pub fn events(&self) -> async_channel::Receiver<AppEvent> {
        self.events_rx.clone()
    }

    /// Execute an off-thread offline `FTS5` Wiki search directly on the blocking pool (never
    /// head-of-line blocked behind network refreshes) and deliver via a runtime-agnostic channel.
    pub fn search_wiki_async(
        &self,
        mode: WikiSearchMode,
        query: String,
        source_kind: Option<String>,
        hide_vaulted: bool,
    ) -> async_channel::Receiver<WikiSearchResult> {
        let (out_tx, out_rx) = async_channel::bounded(1);
        let cache = Arc::clone(&self.cache_db);
        self.runtime.spawn(async move {
            let res = tokio::task::spawn_blocking(move || {
                execute_wiki_search(&cache, mode, &query, source_kind.as_deref(), hide_vaulted)
            })
            .await
            .unwrap_or_default();
            let _ = out_tx.send(res).await;
        });
        out_rx
    }

    /// Access the underlying Tokio runtime handle (primarily for tests).
    pub fn tokio_handle(&self) -> &tokio::runtime::Handle {
        self.runtime.handle()
    }
}

fn default_process_tracker() -> Arc<dyn GameProcessTracker> {
    #[cfg(windows)]
    {
        Arc::new(warmon_platform::windows::WindowsProcessTracker)
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(warmon_platform::linux::LinuxProcessTracker)
    }
}

fn default_memory_reader() -> Arc<dyn GameMemoryReader> {
    #[cfg(windows)]
    {
        Arc::new(warmon_platform::windows::WindowsMemoryReader)
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(warmon_platform::linux::LinuxMemoryReader)
    }
}

fn load_dailies_state(user_db: &UserDb) -> DailiesTrackerState {
    user_db
        .list_pins("dailies_state")
        .ok()
        .and_then(|rows| {
            rows.into_iter()
                .find(|(k, _, _)| k == "v1")
                .and_then(|(_, payload, _)| payload)
                .and_then(|json| serde_json::from_str::<DailiesTrackerState>(&json).ok())
        })
        .unwrap_or_default()
}

fn persist_dailies_state(user_db: &UserDb, state: &DailiesTrackerState, now_ms: i64) {
    if let Ok(json) = serde_json::to_string(state) {
        let _ = user_db.upsert_pin("dailies_state", "v1", Some(&json), now_ms);
    }
}

fn collect_live_dynamic_ids(snap: &WorldStateSnapshot) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    if let Some(ref nw) = snap.nightwave {
        for act in &nw.active_acts {
            if !act.id.is_empty() {
                ids.insert(format!("nw:{}", act.id));
            }
        }
    }
    for alert in &snap.alerts {
        if !alert.id.is_empty() {
            ids.insert(format!("alert:{}", alert.id));
        }
    }
    ids
}

/// Pure cadence check for periodic `RefreshWorldState` scheduling.
///
/// Refreshes every 60 s when World/Dailies views are active or the last fetch was degraded/failed,
/// every 5 min in the background, and promptly (after a 15 s guard) whenever a daily/weekly/Sortie/
/// Archon Hunt reset boundary has passed so active OIDs never stay stale across resets.
fn world_refresh_due(
    elapsed_ms: u64,
    active_views: usize,
    degraded: bool,
    snap: &WorldStateSnapshot,
    now_ms: u64,
) -> bool {
    let expired_boundary = (snap.daily_reset_ms > 0 && now_ms >= snap.daily_reset_ms)
        || (snap.weekly_reset_ms > 0 && now_ms >= snap.weekly_reset_ms)
        || snap
            .cycles
            .iter()
            .any(|c| c.expiry_ms > 0 && now_ms >= c.expiry_ms)
        || snap
            .sortie
            .as_ref()
            .is_some_and(|s| s.expiry_ms > 0 && now_ms >= s.expiry_ms)
        || snap
            .archon_hunt
            .as_ref()
            .is_some_and(|a| a.expiry_ms > 0 && now_ms >= a.expiry_ms);
    if expired_boundary && elapsed_ms >= WORLD_REFRESH_EXPIRY_MIN_GAP_MS {
        return true;
    }
    let interval_ms = if active_views > 0 || degraded {
        WORLD_REFRESH_ACTIVE_MS
    } else {
        WORLD_REFRESH_IDLE_MS
    };
    elapsed_ms >= interval_ms
}

fn enrich_world_state_names(snap: &mut WorldStateSnapshot, catalog: &CatalogState) {
    if catalog.items.is_empty() {
        return;
    }
    if let Some(ref mut baro) = snap.baro {
        for item in &mut baro.inventory {
            if let Some(cat) = catalog.lookup_item(item.internal_path.as_str())
                && !cat.name_en.is_empty()
            {
                item.item_name = cat.name_en.clone();
            }
        }
    }
    if let Some(ref mut varzia) = snap.varzia {
        for item in &mut varzia.inventory {
            if let Some(cat) = catalog.lookup_item(item.internal_path.as_str())
                && !cat.name_en.is_empty()
            {
                item.item_name = cat.name_en.clone();
            }
        }
    }
    if let Some(ref mut darvo) = snap.darvo
        && let Some(ref path) = darvo.internal_path
        && let Some(cat) = catalog.lookup_item(path.as_str())
        && !cat.name_en.is_empty()
    {
        darvo.item_name = cat.name_en.clone();
    }
    if let Some(ref mut cal) = snap.calendar_season {
        for day in &mut cal.days {
            for ev in &mut day.events {
                if let Some(ref path) = ev.internal_path
                    && let Some(cat) = catalog.lookup_item(path.as_str())
                    && !cat.name_en.is_empty()
                {
                    ev.label = cat.name_en.clone();
                }
            }
        }
    }
}

fn spawn_watch_bridge<T: Send + Sync + 'static>(
    rt: &tokio::runtime::Handle,
    mut rx: watch::Receiver<Arc<T>>,
    tx: async_channel::Sender<SliceUpdate>,
    wrap: fn(Arc<T>) -> SliceUpdate,
) {
    rt.spawn(async move {
        while rx.changed().await.is_ok() {
            let snap = rx.borrow_and_update().clone();
            if tx.send(wrap(snap)).await.is_err() {
                break;
            }
        }
    });
}

fn hydrate_initial_seed(
    paths: &DataPaths,
    cache_db: &CacheDb,
    user_db: &UserDb,
) -> Result<bool, AppError> {
    let mut candidate_paths = vec![
        paths.root().join("seed-baseline.zst"),
        PathBuf::from(".cache/seed/seed-baseline.zst"),
    ];
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        candidate_paths.push(exe_dir.join("assets/seed/seed-baseline.zst"));
        candidate_paths.push(exe_dir.join("seed-baseline.zst"));
    }
    for path in candidate_paths {
        if path.exists()
            && let Ok(bytes) = std::fs::read(&path)
            && let Ok(bundle) = cache_db.hydrate_from_zst(&bytes)
        {
            user_db.upsert_baro_visits(&bundle.baro_visits)?;
            return Ok(true);
        }
    }

    // Dev graceful fallback: hydrate from committed synthetic seed so offline boot works out of box.
    if let Ok(bundle) = serde_json::from_str::<SeedBundle>(SYNTHETIC_SEED_FALLBACK) {
        cache_db.hydrate_seed_bundle(&bundle)?;
        user_db.upsert_baro_visits(&bundle.baro_visits)?;
        return Ok(true);
    }

    Ok(false)
}

fn execute_wiki_search(
    cache: &CacheDb,
    mode: WikiSearchMode,
    query: &str,
    source_kind: Option<&str>,
    hide_vaulted: bool,
) -> WikiSearchResult {
    let trimmed = query.trim();
    if trimmed.len() < 2 && source_kind.is_none() {
        return WikiSearchResult {
            query: trimmed.to_owned(),
            ..Default::default()
        };
    }

    let fetch_limit = WIKI_RESULT_CAP + 1;
    match mode {
        WikiSearchMode::Item => {
            let mut items = cache
                .search_catalog(trimmed, fetch_limit)
                .unwrap_or_default();
            if hide_vaulted {
                items.retain(|i| !i.vaulted);
            }
            let truncated = items.len() > WIKI_RESULT_CAP;
            items.truncate(WIKI_RESULT_CAP);
            let drops = cache
                .search_drops(trimmed, source_kind, fetch_limit)
                .unwrap_or_default();
            WikiSearchResult {
                query: trimmed.to_owned(),
                items,
                drops,
                truncated,
            }
        }
        WikiSearchMode::Place => {
            let mut drops = cache
                .search_drops(trimmed, source_kind, fetch_limit)
                .unwrap_or_default();
            let truncated = drops.len() > WIKI_RESULT_CAP;
            drops.truncate(WIKI_RESULT_CAP);
            WikiSearchResult {
                query: trimmed.to_owned(),
                items: Vec::new(),
                drops,
                truncated,
            }
        }
        WikiSearchMode::Enemy => {
            let mut drops = cache
                .search_drops(trimmed, Some("Enemy"), fetch_limit)
                .unwrap_or_default();
            let truncated = drops.len() > WIKI_RESULT_CAP;
            drops.truncate(WIKI_RESULT_CAP);
            WikiSearchResult {
                query: trimmed.to_owned(),
                items: Vec::new(),
                drops,
                truncated,
            }
        }
    }
}

fn check_ocr_assets_present() -> bool {
    if std::env::var_os("ORT_DYLIB_PATH").is_some() {
        return true;
    }
    if Path::new(".cache/ocr-assets/manifest.json").exists() {
        return true;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        return exe_dir.join("assets/ocr-assets/manifest.json").exists();
    }
    false
}

fn default_presentation_tier() -> &'static str {
    if cfg!(windows) {
        "Win32Topmost"
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "WaylandLayerShell"
    } else if std::env::var_os("DISPLAY").is_some() {
        "X11ManagedOverlay"
    } else {
        "DegradedCompanion"
    }
}

fn default_capture_transport() -> &'static str {
    if cfg!(windows) {
        "Win32BitBlt"
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "WaylandWlrScreencopy"
    } else if std::env::var_os("DISPLAY").is_some() {
        "X11Shm"
    } else {
        "Unavailable"
    }
}

fn default_hotkey_backend() -> &'static str {
    if cfg!(windows) {
        "Win32GlobalHotkey"
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "CliSocketOnly"
    } else {
        "X11GlobalHotkey"
    }
}

/// Send a CLI `warmon trigger <action>` to an already-running WarMon instance for `<data_dir>`.
pub fn send_trigger_sync(data_dir: &Path, action: TriggerAction) -> Result<(), AppError> {
    warmon_platform::ipc::send_command_sync(data_dir, &IpcCommand::Trigger(action))?;
    Ok(())
}

/// Output structure for `warmon replay <path>` driven by `warmon_domain::TelemetryReducer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub path: String,
    pub lines_read: usize,
    pub events_emitted: usize,
    pub events: Vec<warmon_domain::GameEvent>,
}

/// Parse the leading `<seconds>.<millis>` timestamp from a Warframe `EE.log` line.
fn parse_ee_log_timestamp_ms(line: &str) -> Option<u64> {
    let token = line.split_whitespace().next()?;
    let (secs_s, frac_s) = token.split_once('.')?;
    if secs_s.is_empty() || !secs_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: u64 = secs_s.parse().ok()?;
    let mut frac_ms: u64 = 0;
    for (i, b) in frac_s.bytes().take(3).enumerate() {
        if !b.is_ascii_digit() {
            return None;
        }
        let mult = match i {
            0 => 100,
            1 => 10,
            _ => 1,
        };
        frac_ms += u64::from(b - b'0') * mult;
    }
    secs.checked_mul(1_000)?.checked_add(frac_ms)
}

/// Redact player/partner identifiers on structured `GameEvent` values before CLI serialization.
fn redact_replay_event(mut ev: warmon_domain::GameEvent) -> warmon_domain::GameEvent {
    match &mut ev.event {
        GameEventKind::WhisperReceived { sender } => {
            "<PLAYER>".clone_into(sender);
        }
        GameEventKind::TradePartnerDetected { partner } => {
            "<PLAYER>".clone_into(partner);
        }
        GameEventKind::TradeCompleted(trade) if trade.partner.is_some() => {
            trade.partner = Some("<PLAYER>".to_owned());
        }
        _ => {}
    }
    ev
}

fn replay_from_reader<R: std::io::Read>(
    reader: R,
    max_bytes: u64,
    display_path: &Path,
) -> Result<ReplaySummary, AppError> {
    use std::io::{BufRead as _, BufReader};

    let mut limited = BufReader::new(reader.take(max_bytes.saturating_add(1)));
    let mut reducer = TelemetryReducer::new();
    let mut events = Vec::new();
    let mut lines_read = 0usize;
    let mut bytes_read = 0u64;
    let mut virtual_ms: u64 = 1_000;
    let mut pending_deadline: Option<u64> = None;
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let n = limited.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        bytes_read = bytes_read.saturating_add(n as u64);
        if bytes_read > max_bytes {
            return Err(AppError::Runtime(format!(
                "replay input exceeded {max_bytes}-byte limit (possible gzip bomb)"
            )));
        }
        lines_read += 1;
        let line = String::from_utf8_lossy(&buf);
        let clean = line.trim_end_matches(['\r', '\n']);

        if let Some(ts_ms) = parse_ee_log_timestamp_ms(clean) {
            virtual_ms = virtual_ms.max(ts_ms.max(1_000));
        } else {
            virtual_ms = virtual_ms.saturating_add(100);
        }

        // Only advance timers whose deadline occurred on or before the current line's timestamp.
        while let Some(deadline) = pending_deadline
            && deadline <= virtual_ms
        {
            let tick_out = reducer.step(TelemetryInput::Tick { now_ms: deadline });
            events.extend(tick_out.events.into_iter().map(redact_replay_event));
            pending_deadline = tick_out.next_deadline_ms.filter(|&d| d > deadline);
        }

        let out = reducer.step(TelemetryInput::FileLine {
            now_ms: virtual_ms,
            line: clean.to_owned(),
        });
        events.extend(out.events.into_iter().map(redact_replay_event));
        pending_deadline = out.next_deadline_ms;
    }

    // Flush any remaining deadline at EOF.
    let mut flush_guard = 0usize;
    while let Some(deadline) = pending_deadline
        && flush_guard < 16
    {
        flush_guard += 1;
        let tick_ms = virtual_ms.max(deadline);
        let tick_out = reducer.step(TelemetryInput::Tick { now_ms: tick_ms });
        events.extend(tick_out.events.into_iter().map(redact_replay_event));
        pending_deadline = tick_out.next_deadline_ms.filter(|&d| d > tick_ms);
    }

    let scrubber = PrivacyScrubber::default();
    Ok(ReplaySummary {
        path: scrubber.scrub(&display_path.to_string_lossy()),
        lines_read,
        events_emitted: events.len(),
        events,
    })
}

/// Headlessly replay a `.log` or `.log.gz` file through `TelemetryReducer` before GPUI init.
/// Streams bounded decompressed bytes (256 MiB cap), advances deadlines by recorded timestamps,
/// and redacts player/partner PII before returning.
pub fn replay_file(path: &Path) -> Result<ReplaySummary, AppError> {
    use std::fs::File;
    use std::io::Read as _;

    let mut magic = [0u8; 2];
    let mut peek = File::open(path)?;
    let is_gz = path.extension().and_then(|e| e.to_str()) == Some("gz")
        || (peek.read(&mut magic).unwrap_or(0) == 2 && magic == [0x1F, 0x8B]);
    let file = File::open(path)?;
    if is_gz {
        replay_from_reader(
            flate2::read::GzDecoder::new(file),
            importers::MAX_EE_LOG_IMPORT_BYTES,
            path,
        )
    } else {
        replay_from_reader(file, importers::MAX_EE_LOG_IMPORT_BYTES, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_worker::{process_ensure_icons_batch, publish_and_prune_icon_paths};
    use warmon_domain::MissionEndKind;
    use warmon_network::ICON_CACHE_MAX_BYTES;
    use warmon_platform::{FileLogWatcher, LogFileWatcher};

    #[test]
    fn headless_boot_hydrates_seed_searches_wiki_and_persists_pins() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot headless");

        let slices = app.slices();
        assert!(slices.catalog.borrow().hydrated_from_seed);
        assert!(slices.catalog.borrow().item_count >= 15);
        assert_eq!(slices.world.borrow().snapshot.cycles.len(), 4);
        assert_eq!(slices.world.borrow().baro_history.len(), 1);

        let (reply_tx, reply_rx) = oneshot::channel();
        app.dispatch(AppCommand::SearchWiki {
            mode: WikiSearchMode::Item,
            query: "Ash Prime".into(),
            source_kind: None,
            hide_vaulted: false,
            reply: reply_tx,
        });
        let wiki_res = app.tokio_handle().block_on(reply_rx).expect("wiki reply");
        assert!(wiki_res.items.iter().any(|h| h.name_en == "Ash Prime"));

        app.dispatch(AppCommand::ToggleDailyPin {
            key: "2026-12-13:sortie".into(),
            checked: true,
        });
        let (ping_tx, ping_rx) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ping_tx });
        assert!(app.tokio_handle().block_on(ping_rx).expect("pong"));
        assert!(
            slices
                .world
                .borrow()
                .checked_dailies
                .contains("2026-12-13:sortie")
        );

        app.dispatch(AppCommand::Trigger(TriggerAction::ScanRelicRewards));
        let ev = app
            .tokio_handle()
            .block_on(app.events().recv())
            .expect("event");
        assert_eq!(
            ev,
            AppEvent::TriggerReceived(TriggerAction::ScanRelicRewards)
        );

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn headless_e2e_inventory_mismatch_guard_and_post_eom_heap_diff_mission_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        let base_json = br#"{"AccountId":"507f1f77bcf86cd799439011","MiscItems":[{"ItemType":"/Lotus/Types/Items/MiscItems/OrokinCell","ItemCount":4}],"RegularCredits":20000,"FusionPoints":1000,"LastInventorySync":{"$oid":"675c10000000000000000001"}}"#;
        let (tx1, rx1) = oneshot::channel();
        app.dispatch(AppCommand::ImportInventoryRaw {
            bytes: base_json.to_vec(),
            is_alecaframe: false,
            source: "live_memory".into(),
            force_rebind: false,
            reply: tx1,
        });
        let imported = app
            .tokio_handle()
            .block_on(rx1)
            .expect("recv")
            .expect("import ok");
        assert_eq!(imported, 1);

        // Foreign AccountId rejected by default (single-account mismatch guard).
        let foreign_json = br#"{"AccountId":"aaaaaaaaaaaaaaaaaaaaaaaa","MiscItems":[],"LastInventorySync":{"$oid":"675c10050000000000000001"}}"#;
        let (tx_bad, rx_bad) = oneshot::channel();
        app.dispatch(AppCommand::ImportInventoryRaw {
            bytes: foreign_json.to_vec(),
            is_alecaframe: false,
            source: "inventory_file".into(),
            force_rebind: false,
            reply: tx_bad,
        });
        assert!(app.tokio_handle().block_on(rx_bad).expect("recv").is_err());

        // Post-EOM resident heap snapshot diffs positive gains into a persisted MissionRun.
        let post_json = br#"{"AccountId":"507f1f77bcf86cd799439011","MiscItems":[{"ItemType":"/Lotus/Types/Items/MiscItems/OrokinCell","ItemCount":7}],"RegularCredits":32500,"FusionPoints":1400,"LastInventorySync":{"$oid":"675c10200000000000000001"}}"#;
        let sync_ms = warmon_domain::decode_mongo_oid_ms("675c10200000000000000001").expect("oid");
        let (tx2, rx2) = oneshot::channel();
        app.dispatch(AppCommand::RecordPostEomHeapSnapshot {
            raw_json: post_json.to_vec(),
            mission_ended_at_ms: sync_ms,
            mission_type: Some("Capture".into()),
            location: Some("Void/Ukko".into()),
            reply: tx2,
        });
        let run = app
            .tokio_handle()
            .block_on(rx2)
            .expect("recv")
            .expect("diff ok")
            .expect("mission run created");
        assert_eq!(run.credits_gained, 12_500);
        assert_eq!(run.endo_gained, 400);
        assert_eq!(run.items[0].quantity, 3);
        assert_eq!(app.slices().runs.borrow().mission_runs.len(), 1);

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn headless_e2e_trade_match_and_bulk_sell_crash_reconciliation() {
        use warmon_domain::{
            MarketSlug, MarketVariant, OrderIntentState, TradeDirection, TradeItemLine,
        };

        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        let ash_variant =
            MarketVariant::new(MarketSlug::new("ash_prime_set").expect("slug"), None, None);
        let loki_variant =
            MarketVariant::new(MarketSlug::new("loki_prime_set").expect("slug"), None, None);

        app.dispatch(AppCommand::SetMarketSession {
            authenticated: true,
            market_slug: Some("tenno_seller".into()),
            presence: None,
            my_orders: vec![MyMarketOrder {
                order_id: "ord-ash-1".into(),
                item_id: "item-ash".into(),
                variant: ash_variant.clone(),
                order_type: "sell".into(),
                platinum: 80,
                quantity: 2,
                per_trade: Some(1),
                amber_stars: None,
                cyan_stars: None,
                visible: true,
                synced_at_ms: 1_000,
            }],
            my_riven_contracts: Vec::new(),
        });

        // 1. Completed trade matches the live sell order via 3-stage matcher and persists.
        let trade = TradeRecord {
            id: "tr-e2e-1".into(),
            occurred_at_ms: 2_000,
            trade_type: "sale".into(),
            partner_name: Some("BuyerTenno".into()),
            plat_gained: 80,
            plat_spent: 0,
            credits_tax: Some(40_000),
            source: "live".into(),
            source_record_id: Some("live-1".into()),
            import_batch_id: None,
            log_stamp: None,
            notes: None,
            edited_at_ms: None,
            items: vec![TradeItemLine {
                direction: TradeDirection::Given,
                internal_path: None,
                market_slug: Some(MarketSlug::new("ash_prime_set").expect("slug")),
                item_name: "Ash Prime Set".into(),
                quantity: 1,
                mod_rank: -1,
                subtype: String::new(),
            }],
        };
        let (tx_t, rx_t) = oneshot::channel();
        app.dispatch(AppCommand::RecordCompletedTrade {
            trade: Box::new(trade),
            reply: tx_t,
        });
        let matched = app
            .tokio_handle()
            .block_on(rx_t)
            .expect("recv")
            .expect("record trade")
            .expect("stage1 match");
        assert_eq!(matched.match_stage, "stage1_exact");
        assert_eq!(matched.wfm_order_id.as_deref(), Some("ord-ash-1"));
        assert_eq!(app.slices().market.borrow().trades.len(), 1);

        // 2. Crash-safe BulkSellBatch: stage 1 `in_flight` + 1 `pending` intent, then reconcile
        // against remote WFM orders (confirming the `in_flight` intent already landed remotely).
        let (tx_b, rx_b) = oneshot::channel();
        app.dispatch(AppCommand::StageBulkSellBatch {
            batch_id: "batch-e2e-1".into(),
            created_at_ms: 3_000,
            intents: vec![
                BulkSellIntent {
                    id: "int-1".into(),
                    batch_id: "batch-e2e-1".into(),
                    variant: ash_variant.clone(),
                    wfm_item_id: "item-ash".into(),
                    action: "create_sell".into(),
                    existing_order_id: None,
                    target_platinum: 80,
                    target_quantity: 2,
                    per_trade: Some(1),
                    visible: true,
                    state: OrderIntentState::InFlight,
                    wfm_order_id: None,
                    error_text: None,
                    updated_at_ms: 3_000,
                },
                BulkSellIntent {
                    id: "int-2".into(),
                    batch_id: "batch-e2e-1".into(),
                    variant: loki_variant,
                    wfm_item_id: "item-loki".into(),
                    action: "create_sell".into(),
                    existing_order_id: None,
                    target_platinum: 120,
                    target_quantity: 1,
                    per_trade: Some(1),
                    visible: true,
                    state: OrderIntentState::Pending,
                    wfm_order_id: None,
                    error_text: None,
                    updated_at_ms: 3_000,
                },
            ],
            reply: tx_b,
        });
        assert_eq!(
            app.tokio_handle()
                .block_on(rx_b)
                .expect("recv")
                .expect("stage"),
            2
        );

        let (tx_r, rx_r) = oneshot::channel();
        app.dispatch(AppCommand::ReconcileBulkSellIntents {
            remote_orders: vec![MyMarketOrder {
                order_id: "ord-ash-1".into(),
                item_id: "item-ash".into(),
                variant: ash_variant,
                order_type: "sell".into(),
                platinum: 80,
                quantity: 2,
                per_trade: Some(1),
                amber_stars: None,
                cyan_stars: None,
                visible: true,
                synced_at_ms: 4_000,
            }],
            reply: tx_r,
        });
        let (reconciled, pending) = app
            .tokio_handle()
            .block_on(rx_r)
            .expect("recv")
            .expect("reconcile");
        assert_eq!(reconciled, 1);
        assert_eq!(pending, 1);
        assert_eq!(app.slices().market.borrow().incomplete_bulk_intents, 1);

        // 3. M4.2 Wired E2E: TradeCompleted enqueued TradeNotification -> F9 `+rep` generates clipboard copy.
        let (tx_rep, rx_rep) = oneshot::channel();
        app.dispatch(AppCommand::TriggerOverlayPlusRep { reply: tx_rep });
        let rep_msg = app
            .tokio_handle()
            .block_on(rx_rep)
            .expect("recv")
            .expect("+rep message");
        assert!(rep_msg.contains("BuyerTenno"));

        // 4. M4.2 Wired E2E: RelicRewards scan -> hide-before-capture -> generation-token OCR completion.
        let (tx_scan, rx_scan) = oneshot::channel();
        app.dispatch(AppCommand::TriggerOverlayScan {
            role: OverlayRole::RelicRewards,
            reply: tx_scan,
        });
        let req = app
            .tokio_handle()
            .block_on(rx_scan)
            .expect("recv")
            .expect("capture req");
        assert!(req.hide_roles.contains(&OverlayRole::TradeNotification));

        let (tx_done, rx_done) = oneshot::channel();
        app.dispatch(AppCommand::CompleteOverlayCapture {
            role: OverlayRole::RelicRewards,
            generation: req.generation,
            summary: "Khora Prime Systems Blueprint (45p) · Fang Prime Handle (15p)".into(),
            reply: tx_done,
        });
        let snap = app.tokio_handle().block_on(rx_done).expect("recv");
        assert_eq!(snap.active_modal, Some(OverlayRole::RelicRewards));
        assert!(
            snap.visible_roles
                .iter()
                .any(|r| r.role == OverlayRole::RelicRewards && r.payload_summary.contains("45p"))
        );

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn headless_e2e_dailies_auto_completion_and_customization_persist() {
        let tmp = tempfile::tempdir().expect("tempdir");
        {
            let app = AppHandle::boot_headless(&AppBootConfig {
                data_dir: tmp.path().to_path_buf(),
                safe_mode: false,
            })
            .expect("boot");

            let now_ms = SystemClock.now_ms();
            let future_ms = now_ms + 86_400_000;
            let raw_inv = serde_json::json!({
                "AccountId": "507f1f77bcf86cd799439011",
                "Suits": [],
                "DailyAffiliation": 0,
                "DailyFocus": 25_000,
                "EntratiVaultCountLastPeriod": 4,
                "EntratiVaultCountResetDate": { "$date": { "$numberLong": future_ms.to_string() } },
                "PeriodicMissionCompletions": [
                    { "tag": "GetClem", "date": { "$date": { "$numberLong": now_ms.to_string() } } }
                ]
            })
            .to_string();

            let (tx, rx) = oneshot::channel();
            app.dispatch(AppCommand::ImportInventoryRaw {
                bytes: raw_inv.into_bytes(),
                is_alecaframe: false,
                source: "inventory_file".into(),
                force_rebind: false,
                reply: tx,
            });
            app.tokio_handle()
                .block_on(rx)
                .expect("recv")
                .expect("import");

            app.dispatch(AppCommand::AddCustomDaily {
                label: "Craft Forma".into(),
                period: ChecklistUserPeriod::Daily,
            });
            app.dispatch(AppCommand::ToggleDailyHidden {
                id: "simaris".into(),
            });
            app.dispatch(AppCommand::SetDailyCount {
                id: "custom:1".into(),
                period_key: Some("daily:9999999999999".into()),
                count: 1,
            });

            let (ptx, prx) = oneshot::channel();
            app.dispatch(AppCommand::Ping { reply: ptx });
            assert!(app.tokio_handle().block_on(prx).expect("pong"));

            let ws = app.slices().world.borrow().clone();
            assert!(ws.auto_dailies.has_inventory);
            assert_eq!(
                ws.auto_dailies
                    .tasks
                    .get("syndicateStanding")
                    .map(|t| t.count),
                Some(1)
            );
            assert_eq!(
                ws.auto_dailies.tasks.get("netracells").map(|t| t.count),
                Some(4)
            );
            assert_eq!(ws.auto_dailies.tasks.get("clem").map(|t| t.count), Some(1));
            assert!(ws.dailies.hidden.contains("simaris"));
            assert_eq!(ws.dailies.custom.len(), 1);
            assert_eq!(ws.dailies.custom[0].label, "Craft Forma");
            app.dispatch(AppCommand::Shutdown);
        }

        // Reboot against same data_dir and verify customization + auto-dailies rehydrate cleanly.
        let app2 = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("reboot");
        let ws2 = app2.slices().world.borrow().clone();
        assert!(ws2.dailies.hidden.contains("simaris"));
        assert_eq!(ws2.dailies.custom.len(), 1);
        assert_eq!(ws2.dailies.custom[0].label, "Craft Forma");
        assert!(ws2.auto_dailies.has_inventory);
        assert_eq!(
            ws2.auto_dailies.tasks.get("netracells").map(|t| t.count),
            Some(4)
        );
        app2.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn world_refresh_due_respects_active_idle_degraded_and_expiry_boundaries() {
        let now_ms = 1_797_291_477_000u64;
        let mut snap = offline_world_state(now_ms);
        snap.daily_reset_ms = now_ms + 3_600_000;
        snap.weekly_reset_ms = now_ms + 86_400_000;
        snap.archon_hunt = Some(warmon_domain::ArchonHunt {
            id: "6b1f2dfe7de1d337aaf80f3c".into(),
            boss: "Boreal".into(),
            shard_color: "Azure".into(),
            activation_ms: now_ms - 86_400_000,
            expiry_ms: now_ms + 86_400_000,
            missions: vec![],
        });

        // Idle, healthy, before expiry: waits 5 min (300_000 ms).
        assert!(!world_refresh_due(60_000, 0, false, &snap, now_ms));
        assert!(world_refresh_due(300_000, 0, false, &snap, now_ms));

        // Active World/Dailies view: refreshes every 60 s.
        assert!(!world_refresh_due(59_000, 1, false, &snap, now_ms));
        assert!(world_refresh_due(60_000, 1, false, &snap, now_ms));

        // Degraded / failed fetch: retries every 60 s even when idle.
        assert!(!world_refresh_due(59_000, 0, true, &snap, now_ms));
        assert!(world_refresh_due(60_000, 0, true, &snap, now_ms));

        // Archon Hunt reset boundary crossed: refreshes promptly after 15 s guard.
        let past_expiry = snap.archon_hunt.as_ref().expect("archon").expiry_ms + 1_000;
        assert!(!world_refresh_due(10_000, 0, false, &snap, past_expiry));
        assert!(world_refresh_due(15_000, 0, false, &snap, past_expiry));

        // Planetary cycle boundary crossed: refreshes promptly after 15 s guard.
        let past_cycle = snap
            .cycles
            .iter()
            .map(|c| c.expiry_ms)
            .min()
            .expect("cycles")
            + 1_000;
        assert!(!world_refresh_due(10_000, 0, false, &snap, past_cycle));
        assert!(world_refresh_due(15_000, 0, false, &snap, past_cycle));
    }

    #[test]
    fn is_fresher_inventory_detects_sync_oid_or_timestamp_advance() {
        let base = NormalizedInventory {
            last_inventory_sync_oid: Some("65f00000000000000000000a".into()),
            sync_at_ms: 1_000_000,
            ..Default::default()
        };
        let same = base.clone();
        assert!(!is_fresher_inventory(Some(&base), &same, 1_005_000));

        let newer_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("65f00000000000000000000b".into()),
            sync_at_ms: 1_000_000,
            ..Default::default()
        };
        assert!(is_fresher_inventory(Some(&base), &newer_oid, 1_005_000));

        let newer_ts = NormalizedInventory {
            last_inventory_sync_oid: Some("65f00000000000000000000a".into()),
            sync_at_ms: 1_001_000,
            ..Default::default()
        };
        assert!(is_fresher_inventory(Some(&base), &newer_ts, 1_005_000));

        // Without a baseline, require sync_at_ms within 30 s before mission end (or 0/unknown).
        let stale_no_base = NormalizedInventory {
            sync_at_ms: 900_000,
            ..Default::default()
        };
        assert!(!is_fresher_inventory(None, &stale_no_base, 1_000_000));
        let fresh_no_base = NormalizedInventory {
            sync_at_ms: 995_000,
            ..Default::default()
        };
        assert!(is_fresher_inventory(None, &fresh_no_base, 1_000_000));
    }

    #[test]
    fn eom_log_line_and_handle_mission_ended_update_inventory_dailies_and_runs() {
        use std::io::Write as _;

        let tmp = tempfile::tempdir().expect("tempdir");
        let inv_file = tmp.path().join("inventory.json");
        let ee_log = tmp.path().join("EE.log");

        // 1. Pre-mission inventory: last week's Archon Hunt OID + 100k credits.
        let now_ms = SystemClock.now_ms() as i64;
        let pre_inv = serde_json::json!({
            "AccountId": "507f1f77bcf86cd799439011",
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80001" },
            "RegularCredits": 100_000,
            "Suits": [],
            "LastLiteSortieReward": [{
                "SortieId": { "$oid": "6b15f37e18ecd923fdf1e97f" }
            }]
        })
        .to_string();
        std::fs::write(&inv_file, &pre_inv).expect("write pre inv");
        std::fs::write(&ee_log, "1.000 Sys [Info]: Logging in as Tenno\n").expect("write ee");

        let watcher = FileLogWatcher::new();
        let ctx = watcher.bootstrap_and_seek_eof(&ee_log).expect("bootstrap");
        let mut reducer = TelemetryReducer::new();
        let _ = reducer.step(TelemetryInput::BootstrapSnapshot {
            now_ms: now_ms as u64,
            context: ctx,
        });

        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        // Configure InventoryFile source pointing to our temp inventory.json and import baseline.
        let mut cfg = app.slices().config.borrow().config.clone();
        cfg.inventory_source = InventorySource::InventoryFile;
        cfg.inventory_file_path = Some(inv_file.to_string_lossy().into_owned());
        app.dispatch(AppCommand::UpdateConfig(Box::new(cfg)));
        assert!(app.flush_config_sync().is_ok());
        app.dispatch(AppCommand::SyncInventoryNow);

        let (ptx, prx) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx });
        assert!(app.tokio_handle().block_on(prx).expect("pong"));
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            100_000
        );
        assert_eq!(app.slices().runs.borrow().mission_runs.len(), 0);

        // 2. Mission finishes in EE.log and inventory updates with this week's Archon Hunt OID.
        let post_inv = serde_json::json!({
            "AccountId": "507f1f77bcf86cd799439011",
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80002" },
            "RegularCredits": 150_000,
            "Suits": [],
            "LastLiteSortieReward": [{
                "SortieId": { "$oid": "6b1f2dfe7de1d337aaf80f3c" }
            }]
        })
        .to_string();
        std::fs::write(&inv_file, &post_inv).expect("write post inv");

        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&ee_log)
            .expect("open ee");
        writeln!(f, "24728.936 Script [Info]: EndOfMatch.lua: Initialize").expect("write");
        writeln!(
            f,
            "24728.938 Script [Info]: EndOfMatch.lua: Mission Succeeded"
        )
        .expect("write");
        writeln!(
            f,
            "24729.213 Script [Info]: EndOfMatch.lua: DbUpdateComplete"
        )
        .expect("write");

        let (new_lines, truncated) = watcher.poll_new_lines().expect("poll");
        assert!(!truncated);
        let mut ended_events = Vec::new();
        for line in new_lines {
            let out = reducer.step(TelemetryInput::FileLine {
                now_ms: (now_ms + 5_000) as u64,
                line,
            });
            for ev in out.events {
                if matches!(
                    ev.event,
                    GameEventKind::MissionEnded {
                        end_kind: MissionEndKind::Completed,
                        is_hub: false
                    }
                ) {
                    ended_events.push(ev);
                }
            }
        }
        // Echo dedup emits exactly one MissionEnded across the EndOfMatch lines.
        assert_eq!(ended_events.len(), 1);

        // Dispatch HandleMissionEnded as the live EE.log watcher does after POST_EOM_SYNC_DELAY_MS.
        app.dispatch(AppCommand::HandleMissionEnded {
            mission_ended_at_ms: ended_events[0].observed_at_ms as i64,
            mission_type: Some("Archon Hunt".into()),
            location: Some("Oro (Earth)".into()),
        });

        let (ptx2, prx2) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx2 });
        assert!(app.tokio_handle().block_on(prx2).expect("pong"));

        // Inventory updated, approximate MissionRun recorded, and raw snapshot has the new Archon OID.
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            150_000
        );
        let runs = app.slices().runs.borrow().clone();
        assert_eq!(runs.mission_runs.len(), 1);
        assert_eq!(runs.mission_runs[0].credits_gained, 50_000);
        assert!(runs.mission_runs[0].is_approximate);

        // Verify the persisted raw snapshot immediately evaluates Archon Hunt as complete against
        // a WorldState carrying this week's OID.
        let mut ws = offline_world_state((now_ms + 5_000) as u64);
        ws.archon_hunt = Some(warmon_domain::ArchonHunt {
            id: "6b1f2dfe7de1d337aaf80f3c".into(),
            boss: "Boreal".into(),
            shard_color: "Azure".into(),
            activation_ms: 0,
            expiry_ms: (now_ms + 86_400_000) as u64,
            missions: vec![],
        });
        let raw_parsed: serde_json::Value =
            serde_json::from_str(&post_inv).expect("parse post inv");
        let auto = evaluate_auto_dailies(
            Some(&raw_parsed),
            Some((now_ms + 5_000) as u64),
            &ws,
            (now_ms + 5_000) as u64,
        );
        assert_eq!(auto.tasks.get("archonHunt").map(|t| t.count), Some(1));

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn boot_preloads_cached_icons_from_disk_and_skips_missing_files() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = DataPaths::new(tmp.path());
        paths.ensure_dirs().expect("dirs");

        let icon_dir = paths.icon_cache_dir();
        let present_file = icon_dir.join("aaa111.png");
        std::fs::write(&present_file, b"fake-png-bytes").expect("write icon");

        let cache_db = CacheDb::open(paths.cache_db()).expect("cache db");
        cache_db
            .record_icon_and_evict(
                "/Lotus/Types/Items/PresentItem",
                "aaa111",
                "png",
                14,
                1_000,
                ICON_CACHE_MAX_BYTES,
            )
            .expect("record present");
        cache_db
            .record_icon_and_evict(
                "/Lotus/Types/Items/MissingOnDisk",
                "bbb222",
                "png",
                14,
                1_000,
                ICON_CACHE_MAX_BYTES,
            )
            .expect("record missing");
        drop(cache_db);

        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot headless");

        // Present cached icon is immediately available on frame 1 with zero EnsureIcons calls.
        let cat = app.slices().catalog.borrow().clone();
        assert_eq!(
            cat.local_icon_for("/Lotus/Types/Items/PresentItem"),
            Some(&present_file)
        );
        assert_eq!(cat.local_icon_for("/Lotus/Types/Items/MissingOnDisk"), None);

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn ensure_icons_streams_fast_icons_before_slow_straggler_finishes() {
        use std::collections::BTreeMap;
        use std::io::Cursor;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use warmon_domain::{CatalogItem, InternalPath};
        use warmon_network::IconCdnEndpoints;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("rt");

        rt.block_on(async {
            // Generate a tiny valid 2x2 PNG.
            let mut png_buf = Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(2, 2, image::Rgba([212, 168, 67, 255]))
                .write_to(&mut png_buf, image::ImageFormat::Png)
                .expect("encode png");
            let png_bytes = Arc::new(png_buf.into_inner());

            // Local HTTP server: `/fast.png` answers immediately; `/slow.png` stalls for 900 ms.
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind");
            let addr = listener.local_addr().expect("addr");
            let png_srv = Arc::clone(&png_bytes);
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let body = Arc::clone(&png_srv);
                    tokio::spawn(async move {
                        let mut req = [0u8; 512];
                        let n = sock.read(&mut req).await.unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req[..n]);
                        if req_str.contains("/slow.png") {
                            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                        }
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(&body).await;
                    });
                }
            });

            let tmp = tempfile::tempdir().expect("tempdir");
            let icon_dir = tmp.path().join("icons");
            std::fs::create_dir_all(&icon_dir).expect("mkdir");
            let cache_db = Arc::new(CacheDb::open_in_memory().expect("mem cache"));

            let base_url = format!("http://{addr}");
            let fetcher = IconFetcher::new(IconCdnEndpoints {
                de_content_base: base_url.clone(),
                browse_wf_base: base_url.clone(),
                wfcd_img_base: base_url,
            })
            .expect("fetcher");

            let items = vec![
                CatalogItem {
                    internal_path: InternalPath::normalize_lossy("/Lotus/Fast"),
                    name_en: "Fast".into(),
                    localized_names: BTreeMap::new(),
                    category: "Resource".into(),
                    texture_path: Some("fast.png".into()),
                    vaulted: false,
                    mastery_req: None,
                    max_rank: None,
                    ducats: None,
                    tradable: false,
                    extra: serde_json::json!({}),
                },
                CatalogItem {
                    internal_path: InternalPath::normalize_lossy("/Lotus/Slow"),
                    name_en: "Slow".into(),
                    localized_names: BTreeMap::new(),
                    category: "Resource".into(),
                    texture_path: Some("slow.png".into()),
                    vaulted: false,
                    mastery_req: None,
                    max_rank: None,
                    ducats: None,
                    tradable: false,
                    extra: serde_json::json!({}),
                },
            ];
            let index = CatalogState::build_index(&items);
            let initial_cat = Arc::new(CatalogState {
                item_count: items.len(),
                items: Arc::new(items),
                items_by_path: Arc::new(index),
                ..CatalogState::default()
            });
            let (cat_tx, mut cat_rx) = watch::channel(initial_cat);
            let in_flight = Arc::new(tokio::sync::Mutex::new(HashSet::new()));

            let started = tokio::time::Instant::now();
            process_ensure_icons_batch(
                vec!["/Lotus/Fast".into(), "/Lotus/Slow".into()],
                Some(&fetcher),
                &cache_db,
                &cat_tx,
                &in_flight,
                &icon_dir,
                1_000,
                &tokio::runtime::Handle::current(),
            )
            .await;

            // Fast icon must flush via the 150ms incremental timer well BEFORE the 900ms straggler!
            tokio::time::timeout(std::time::Duration::from_millis(600), cat_rx.changed())
                .await
                .expect("fast icon should stream promptly")
                .expect("watch open");
            let elapsed_fast = started.elapsed();
            let first_snap = cat_rx.borrow().clone();
            assert!(first_snap.local_icon_for("/Lotus/Fast").is_some());
            assert!(
                first_snap.local_icon_for("/Lotus/Slow").is_none(),
                "fast icon should publish before slow straggler completes (elapsed={elapsed_fast:?})"
            );

            // Then the slow icon arrives once its response completes.
            tokio::time::timeout(std::time::Duration::from_secs(2), cat_rx.changed())
                .await
                .expect("slow icon should arrive next")
                .expect("watch open");
            let second_snap = cat_rx.borrow().clone();
            assert!(second_snap.local_icon_for("/Lotus/Fast").is_some());
            assert!(second_snap.local_icon_for("/Lotus/Slow").is_some());

            server.abort();
        });
    }

    #[test]
    fn recipe_fallback_resolves_blueprint_name_and_icon_sources() {
        let items = vec![warmon_domain::CatalogItem {
            internal_path: warmon_domain::InternalPath::normalize_lossy(
                "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
            ),
            name_en: "Pherliac Pods".to_owned(),
            localized_names: std::collections::BTreeMap::new(),
            category: "Gear".to_owned(),
            texture_path: Some(
                "/Lotus/Interface/Icons/StoreIcons/Gear/Spawners/BallSpawnerInfestedBait.png!00_test"
                    .to_owned(),
            ),
            vaulted: false,
            mastery_req: None,
            max_rank: None,
            ducats: None,
            tradable: false,
            extra: serde_json::json!({}),
        }];
        let recipes = vec![warmon_domain::CatalogRecipe {
            recipe_path: warmon_domain::InternalPath::normalize_lossy(
                "/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint",
            ),
            result_path: warmon_domain::InternalPath::normalize_lossy(
                "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
            ),
            result_count: 1,
            build_time_sec: None,
            build_price: None,
            ingredients: Vec::new(),
            extra: serde_json::Value::Null,
        }];
        let mut icon_paths = HashMap::new();
        let result_icon = PathBuf::from("ball_spawner.png");
        icon_paths.insert(
            "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall".to_owned(),
            result_icon.clone(),
        );
        let cat = CatalogState {
            item_count: items.len(),
            recipe_count: recipes.len(),
            items_by_path: Arc::new(CatalogState::build_index(&items)),
            items: Arc::new(items),
            recipes_by_path: Arc::new(CatalogState::build_recipe_index(&recipes)),
            recipes: Arc::new(recipes),
            icon_paths,
            ..CatalogState::default()
        };

        let bp = "/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint";
        assert_eq!(cat.display_name_for(bp), "Pherliac Pods Blueprint");
        assert_eq!(
            cat.lookup_icon_sources(bp).0.as_deref(),
            Some(
                "/Lotus/Interface/Icons/StoreIcons/Gear/Spawners/BallSpawnerInfestedBait.png!00_test"
            )
        );
        assert_eq!(cat.local_icon_for(bp), Some(&result_icon));
    }

    #[test]
    fn set_main_window_bounds_persists_across_restarts_and_respects_safe_mode() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().to_path_buf();

        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: data_dir.clone(),
            safe_mode: false,
        })
        .expect("boot headless");
        app.dispatch(AppCommand::SetMainWindowBounds {
            bounds: [220, 140, 1440, 900],
            presentation: WindowPresentation::Maximized,
            display_uuid: Some("display-uuid-2".to_owned()),
        });
        assert!(app.flush_config_sync().is_ok());
        let (ptx, prx) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx });
        assert!(app.tokio_handle().block_on(prx).expect("ping after save"));
        let snap = app.slices().config.borrow().clone();
        assert_eq!(snap.config.main_window_bounds, Some([220, 140, 1440, 900]));
        assert_eq!(
            snap.config.main_window_presentation,
            WindowPresentation::Maximized
        );
        assert_eq!(
            snap.config.main_window_display_uuid.as_deref(),
            Some("display-uuid-2")
        );
        app.dispatch(AppCommand::Shutdown);
        drop(app);

        // Rebooting into the same data_dir restores the saved window geometry from config.toml.
        let rebooted = AppHandle::boot_headless(&AppBootConfig {
            data_dir: data_dir.clone(),
            safe_mode: false,
        })
        .expect("reboot headless");
        let loaded = rebooted.slices().config.borrow().clone();
        assert_eq!(
            loaded.config.main_window_bounds,
            Some([220, 140, 1440, 900])
        );
        assert_eq!(
            loaded.config.main_window_presentation,
            WindowPresentation::Maximized
        );
        assert_eq!(
            loaded.config.main_window_display_uuid.as_deref(),
            Some("display-uuid-2")
        );
        rebooted.dispatch(AppCommand::Shutdown);
        drop(rebooted);

        // `--safe-mode` opens with default bounds and never overwrites persisted config.toml.
        let safe = AppHandle::boot_headless(&AppBootConfig {
            data_dir: data_dir.clone(),
            safe_mode: true,
        })
        .expect("boot safe mode");
        assert_eq!(
            safe.slices().config.borrow().config.main_window_bounds,
            None
        );
        safe.dispatch(AppCommand::SetMainWindowBounds {
            bounds: [10, 20, 800, 600],
            presentation: WindowPresentation::Windowed,
            display_uuid: None,
        });
        assert!(safe.flush_config_sync().is_ok());
        let (ptx, prx) = oneshot::channel();
        safe.dispatch(AppCommand::Ping { reply: ptx });
        assert!(safe.tokio_handle().block_on(prx).expect("ping safe mode"));
        safe.dispatch(AppCommand::Shutdown);
        drop(safe);

        let (on_disk, err) =
            load_toml_or_default::<AppConfig>(&DataPaths::new(&data_dir).config_toml())
                .expect("read config.toml");
        assert!(err.is_none());
        assert_eq!(on_disk.main_window_bounds, Some([220, 140, 1440, 900]));
        assert_eq!(
            on_disk.main_window_presentation,
            WindowPresentation::Maximized
        );
        assert_eq!(
            on_disk.main_window_display_uuid.as_deref(),
            Some("display-uuid-2")
        );
    }

    #[test]
    fn monotonic_freshness_rejects_older_sync_timestamp_and_older_oid() {
        let base = NormalizedInventory {
            last_inventory_sync_oid: Some("65f000000000000000000010".into()),
            sync_at_ms: 2_000_000,
            ..Default::default()
        };
        let older_time_different_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("65f000000000000000000005".into()),
            sync_at_ms: 1_900_000,
            ..Default::default()
        };
        assert!(!is_fresher_inventory(
            Some(&base),
            &older_time_different_oid,
            2_000_000
        ));

        let same_time_older_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("65f000000000000000000009".into()),
            sync_at_ms: 2_000_000,
            ..Default::default()
        };
        assert!(!is_fresher_inventory(
            Some(&base),
            &same_time_older_oid,
            2_000_000
        ));

        let newer_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("65f000000000000000000011".into()),
            sync_at_ms: 2_000_000,
            ..Default::default()
        };
        assert!(is_fresher_inventory(Some(&base), &newer_oid, 2_000_000));

        // Malformed non-24-hex ObjectIds (e.g. `"zzzz"`) must NEVER bypass freshness via string comparison.
        let malformed_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("zzzz".into()),
            sync_at_ms: 0,
            ..Default::default()
        };
        assert!(!is_fresher_inventory(
            Some(&base),
            &malformed_oid,
            2_000_000
        ));
        assert!(!is_fresher_inventory(None, &malformed_oid, 2_000_000));
    }

    #[test]
    fn replay_redacts_player_names_and_respects_log_timestamps() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let log_path = tmp.path().join("ee_replay.log");
        std::fs::write(
            &log_path,
            "10.000 Script [Info]: Whisper from SecretTenno: WTB Ash Prime\n\
             11.000 Script [Info]: TradeDialog: partner=TradePartnerXYZ\n\
             12.500 Script [Info]: Are you sure you want to accept this trade?\rYou will receive:\r50 Platinum\rYou will give:\rAsh Prime Blueprint\n\
             14.000 Script [Info]: Trade confirmed\n",
        )
        .expect("write log");

        let summary = replay_file(&log_path).expect("replay");
        let json = serde_json::to_string(&summary).expect("serialize");
        assert!(!json.contains("SecretTenno"), "whisper sender leaked");
        assert!(!json.contains("TradePartnerXYZ"), "trade partner leaked");
        assert!(
            summary
                .events
                .iter()
                .any(|e| matches!(e.event, GameEventKind::TradeCompleted(_))),
            "trade must complete cleanly without premature deadline expiry between 12.5s and 14.0s"
        );
    }

    #[test]
    fn flush_config_sync_persists_concurrent_patch_and_window_bounds() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        app.patch_config(|cfg| {
            cfg.ui_scale = 1.15;
            cfg.setup_completed = true;
        });
        app.patch_config(|cfg| {
            cfg.close_to_tray = true;
        });
        app.patch_overlay_config(|ov| {
            if let Some(role) = ov.roles.get_mut(&warmon_domain::OverlayRole::KimGuide) {
                role.enabled = false;
            }
        });
        app.patch_workspaces(|ws| {
            ws.active_mut().sidebar_collapsed = true;
        });
        app.dispatch(AppCommand::SetMainWindowBounds {
            bounds: [100, 120, 1300, 820],
            presentation: WindowPresentation::Windowed,
            display_uuid: Some("disp-1".into()),
        });
        app.dispatch(AppCommand::SetKimOptimizeMode(
            KimOptimizeMode::RomanceAndTrust,
        ));
        assert!(app.flush_config_sync().is_ok());

        let paths = DataPaths::new(tmp.path());
        let (on_disk, err) =
            load_toml_or_default::<AppConfig>(&paths.config_toml()).expect("read config.toml");
        assert!(err.is_none());
        assert!((on_disk.ui_scale - 1.15).abs() < 1e-4);
        assert!(on_disk.setup_completed);
        assert!(on_disk.close_to_tray);
        assert_eq!(on_disk.main_window_bounds, Some([100, 120, 1300, 820]));
        assert_eq!(on_disk.kim_optimize_mode, KimOptimizeMode::RomanceAndTrust);

        let (ov_disk, ov_err) = load_toml_or_default::<OverlayConfig>(&paths.overlay_toml())
            .expect("read overlay.toml");
        assert!(ov_err.is_none());
        assert!(
            !ov_disk
                .roles
                .get(&warmon_domain::OverlayRole::KimGuide)
                .expect("kim role")
                .enabled
        );

        let (ws_disk, ws_err) = load_toml_or_default::<WorkspacesConfig>(&paths.workspaces_toml())
            .expect("read workspaces.toml");
        assert!(ws_err.is_none());
        assert!(ws_disk.active().sidebar_collapsed);
        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn flush_config_sync_surfaces_persistence_failure() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        // Replace config.toml with a directory so atomic rename cannot succeed.
        let cfg_path = DataPaths::new(tmp.path()).config_toml();
        let _ = std::fs::remove_file(&cfg_path);
        std::fs::create_dir_all(&cfg_path).expect("dir blocking config.toml");

        app.patch_config(|cfg| {
            cfg.ui_scale = 1.25;
        });
        let err = app
            .flush_config_sync()
            .expect_err("flush must propagate persistence failure");
        assert!(err.contains("config.toml"));
        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn fallback_post_eom_rejects_stale_snapshot_and_mismatched_account_without_leaking_ids() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let inv_file = tmp.path().join("inventory.json");
        let acct_a = "507f1f77bcf86cd799439011";
        let acct_b = "607f1f77bcf86cd799439099";

        let base_json = serde_json::json!({
            "AccountId": acct_a,
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80010" },
            "RegularCredits": 100_000,
            "Suits": []
        })
        .to_string();
        std::fs::write(&inv_file, &base_json).expect("write base");

        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: false,
        })
        .expect("boot");

        let inv_file_str = inv_file.to_string_lossy().into_owned();
        app.patch_config(move |cfg| {
            cfg.inventory_source = InventorySource::InventoryFile;
            cfg.inventory_file_path = Some(inv_file_str);
            cfg.post_eom_heap_diff_enabled = false;
        });
        assert!(app.flush_config_sync().is_ok());

        app.dispatch(AppCommand::SyncInventoryNow);
        let (ptx, prx) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx });
        assert!(app.tokio_handle().block_on(prx).expect("pong"));
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            100_000
        );

        // Stale snapshot on disk (older OID + different credits): fallback EoM must reject it
        // BEFORE committing to SQLite or publishing mission runs.
        let stale_json = serde_json::json!({
            "AccountId": acct_a,
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80005" },
            "RegularCredits": 25_000,
            "Suits": []
        })
        .to_string();
        std::fs::write(&inv_file, &stale_json).expect("write stale");

        app.dispatch(AppCommand::HandleMissionEnded {
            mission_ended_at_ms: 1_900_000_000_000,
            mission_type: Some("Capture".into()),
            location: Some("Void/Ukko".into()),
        });
        let (ptx2, prx2) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx2 });
        assert!(app.tokio_handle().block_on(prx2).expect("pong"));
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            100_000,
            "stale fallback snapshot must not overwrite committed inventory"
        );
        assert_eq!(
            app.slices().runs.borrow().mission_runs.len(),
            0,
            "stale fallback snapshot must not record a mission run"
        );

        // Foreign post-EoM snapshot must be rejected and error message must not leak either AccountId.
        let foreign_json = serde_json::json!({
            "AccountId": acct_b,
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80020" },
            "RegularCredits": 500_000,
            "Suits": []
        })
        .to_string();
        let (rtx, rrx) = oneshot::channel();
        app.dispatch(AppCommand::RecordPostEomHeapSnapshot {
            raw_json: foreign_json.into_bytes(),
            mission_ended_at_ms: 1_900_000_000_000,
            mission_type: Some("Capture".into()),
            location: Some("Void/Ukko".into()),
            reply: rtx,
        });
        let err = app
            .tokio_handle()
            .block_on(rrx)
            .expect("recv")
            .expect_err("foreign account must be rejected");
        assert!(
            !err.contains(acct_a) && !err.contains(acct_b),
            "account mismatch error leaked raw account ID: {err}"
        );
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            100_000
        );

        // Unidentified import on bound profile is rejected unless force_rebind = true.
        let anon_json = br#"{"RegularCredits":777,"Suits":[]}"#;
        let (atx, arx) = oneshot::channel();
        app.dispatch(AppCommand::ImportInventoryRaw {
            bytes: anon_json.to_vec(),
            is_alecaframe: false,
            source: "inventory_file".into(),
            force_rebind: false,
            reply: atx,
        });
        assert!(
            app.tokio_handle().block_on(arx).expect("recv").is_err(),
            "unidentified snapshot must be rejected on bound profile without force_rebind"
        );

        // An intervening regular `SyncInventoryNow` while the stale 25,000-credit file is still on
        // disk MUST NOT overwrite the 100,000-credit baseline while a mission is pending.
        app.dispatch(AppCommand::SyncInventoryNow);
        let (ptx_stale, prx_stale) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx_stale });
        assert!(app.tokio_handle().block_on(prx_stale).expect("pong"));
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            100_000,
            "stale regular sync must not corrupt pending mission baseline"
        );
        assert_eq!(app.slices().runs.borrow().mission_runs.len(), 0);

        // Deferred approximate mission attribution: after the stale EoM file was rejected above,
        // a subsequent fresher regular `SyncInventoryNow` must attribute the deferred mission run
        // atomically with `is_approximate = true` against the preserved 100,000 baseline (75,000 gain).
        let fresh_json = serde_json::json!({
            "AccountId": acct_a,
            "LastInventorySync": { "$oid": "6b1f2dfe7de1d337aaf80030" },
            "RegularCredits": 175_000,
            "Suits": []
        })
        .to_string();
        std::fs::write(&inv_file, &fresh_json).expect("write fresh");
        app.dispatch(AppCommand::SyncInventoryNow);
        let (ptx3, prx3) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: ptx3 });
        assert!(app.tokio_handle().block_on(prx3).expect("pong"));
        assert_eq!(
            app.slices().inventory.borrow().currencies.regular_credits,
            175_000
        );
        let runs_snap = app.slices().runs.borrow().clone();
        assert_eq!(runs_snap.mission_runs.len(), 1);
        assert!(runs_snap.mission_runs[0].is_approximate);
        assert_eq!(runs_snap.mission_runs[0].credits_gained, 75_000);

        // M6: `SetInventorySource` routes its config mutation directly to `config_worker` so
        // `flush_config_sync` persists it immediately without waiting on orchestrator work.
        app.dispatch(AppCommand::SetInventorySource(InventorySource::None));
        assert!(app.flush_config_sync().is_ok());
        let (cfg_disk, cfg_err) =
            load_toml_or_default::<AppConfig>(&DataPaths::new(tmp.path()).config_toml())
                .expect("read config");
        assert!(cfg_err.is_none());
        assert_eq!(cfg_disk.inventory_source, InventorySource::None);

        app.dispatch(AppCommand::Shutdown);
    }

    #[test]
    fn out_of_order_icon_batch_publication_cannot_reinsert_evicted_path() {
        let (cat_tx, cat_rx) = watch::channel(Arc::new(CatalogState::default()));

        // Simulate Batch B (revision 2, evicting `key_a` and publishing `key_b`) reaching the watch
        // BEFORE delayed Batch A (revision 1, publishing `key_a`).
        let mut batch_b = vec![("/Lotus/B".to_owned(), PathBuf::from("/icons/b.png"))];
        publish_and_prune_icon_paths(&cat_tx, 2, &mut batch_b, &["/Lotus/A".to_owned()]);

        let mut delayed_batch_a = vec![("/Lotus/A".to_owned(), PathBuf::from("/icons/a.png"))];
        publish_and_prune_icon_paths(&cat_tx, 1, &mut delayed_batch_a, &[]);

        let state = cat_rx.borrow().clone();
        assert!(
            !state.icon_paths.contains_key("/Lotus/A"),
            "delayed older batch must not reinsert an already-evicted icon path"
        );
        assert_eq!(
            state.icon_paths.get("/Lotus/B"),
            Some(&PathBuf::from("/icons/b.png"))
        );

        // A genuinely newer re-fetch (revision 3) IS allowed to publish `/Lotus/A` again.
        let mut refetch_a = vec![("/Lotus/A".to_owned(), PathBuf::from("/icons/a2.png"))];
        publish_and_prune_icon_paths(&cat_tx, 3, &mut refetch_a, &[]);
        assert_eq!(
            cat_rx.borrow().icon_paths.get("/Lotus/A"),
            Some(&PathBuf::from("/icons/a2.png"))
        );
    }
}
