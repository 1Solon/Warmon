//! Headless WarMon application runtime, Tokio orchestrator, and 3-primitive `AppHandle`.

pub mod card_export;
pub mod diagnostics;
pub mod importers;
pub mod run_archive;
pub mod state;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use warmon_domain::{
    AccountBinding, AppConfig, ArbiRun, BulkSellIntent, ChecklistUserPeriod, DailiesTrackerState,
    GameEventKind, InventorySource, MarketAlertRule, MarketSlug, MarketVariant, MasteryUiPrefs,
    MissionEndKind, MissionRun, MyMarketOrder, MyRivenContract, NormalizedInventory,
    NotificationLogEntry, OverlayConfig, OverlayEffect, OverlayInput, OverlayOrchestrator,
    OverlayRole, OverlaySnapshot, PresenceHold, PrivacyScrubber, ProfitTakerRun, SeedBundle,
    TelemetryInput, TelemetryReducer, TradeOrderMatch, TradeRecord, TriggerAction,
    VendorWeaponOffering, WorkspacesConfig, WorldStateSnapshot, compute_baro_item_history,
    decode_inventory_payload, diff_inventory_snapshots, evaluate_auto_dailies,
    match_trade_to_orders, offline_world_state, parse_personal_profile_json,
    reconcile_in_flight_intents,
};
use warmon_network::{
    CatalogSyncClient, Clock, ICON_CACHE_MAX_BYTES, IconFetcher, NetworkHealth,
    OFFICIAL_WARFRAME_UI_ICONS, RequestPriority, SystemClock, WarframeApiClient, WfmClient,
    WorldStateClient, compact_oversized_cached_icons, parse_wiki_baro_trades,
    parse_wiki_vendor_weapons,
};
use warmon_platform::ipc::{IpcCommand, IpcServerGuard, SingleInstanceAcquisition};
use warmon_platform::{
    FileLogWatcher, GameAuthToken, GameMemoryReader, GameProcessTracker, LogFileWatcher,
    MemoryReadError,
};
use warmon_storage::{
    CacheDb, DataPaths, SyncMeta, UserDb, load_toml_or_default, save_toml_atomic,
};

pub use state::{
    AlertsState, CatalogState, ConfigState, InventoryState, MarketState, NotificationHealth,
    OverlayHealth, RunsState, TelemetryHealth, TelemetryState, WikiSearchMode, WikiSearchResult,
    WorldState,
};

const SYNTHETIC_SEED_FALLBACK: &str =
    include_str!("../../../tests/fixtures/seed/synthetic_seed.json");
const WIKI_RESULT_CAP: usize = 200;
const EE_LOG_POLL_MS: u64 = 500;
const POST_EOM_SYNC_DELAY_MS: u64 = 3_000;
const POST_EOM_HEAP_RETRY_GAP_MS: u64 = 1_000;
const LOGIN_SYNC_DELAY_MS: u64 = 250;
const WORLD_REFRESH_ACTIVE_MS: u64 = 60_000;
const WORLD_REFRESH_IDLE_MS: u64 = 300_000;
const WORLD_REFRESH_EXPIRY_MIN_GAP_MS: u64 = 15_000;
const ICON_FLUSH_BATCH_SIZE: usize = 6;
const ICON_FLUSH_INTERVAL_MS: u64 = 150;
const LIVE_CATALOG_SYNC_KEY: &str = "live_catalog_sync";
const LIVE_CATALOG_SCHEMA_VER: &str = "v2-customs-keys-recipes";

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
    RecordArbiRun(Box<ArbiRun>),
    RecordPtRun(Box<ProfitTakerRun>),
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
    icon_tx: mpsc::UnboundedSender<Vec<String>>,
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
        let (app_cfg, overlay_cfg, workspaces_cfg) = if boot_cfg.safe_mode {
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

        // Hydrate offline baseline seed immediately if `cache.db` was newly built/wiped.
        let hydrated_from_seed = if cache_db.was_rebuilt() {
            hydrate_initial_seed(&paths, &cache_db, &user_db)?
        } else {
            false
        };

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
            last_trigger: None,
        });

        let initial_runs = Arc::new(RunsState {
            mission_runs: user_db.load_mission_runs()?,
            arbi_runs: user_db.load_arbi_runs()?,
            pt_runs: user_db.load_pt_runs()?,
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
        let (icon_tx, mut icon_rx) = mpsc::unbounded_channel::<Vec<String>>();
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

        if enable_live_loops {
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
                    last_pid = pid;

                    let mut tel = (**tel_tx_tick.borrow()).clone();
                    let new_running = pid.is_some();
                    let new_rt = if new_running {
                        "GameRunning"
                    } else {
                        "IdleGameClosed"
                    };
                    if tel.telemetry_health.game_running != new_running
                        || tel.telemetry_health.game_pid != pid
                        || tel.telemetry_health.ee_log_path != ee_path
                    {
                        tel.telemetry_health.game_running = new_running;
                        tel.telemetry_health.game_pid = pid;
                        tel.telemetry_health.ee_log_path = ee_path;
                        new_rt.clone_into(&mut tel.telemetry_health.real_time_status);
                        let _ = tel_tx_tick.send(Arc::new(tel));
                    }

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

            // Authoritative `EE.log` EOF tailer -> `TelemetryReducer` -> post-EoM inventory sync
            // and login fast-retry (`04-inventory-and-telemetry.md §1 & §3`).
            let cmd_tx_log = cmd_tx.clone();
            let tel_rx_log = tel_tx.subscribe();
            let clock_log = Arc::clone(&clock);
            let rt_log = runtime.handle().clone();
            runtime.spawn(async move {
                let watcher = Arc::new(FileLogWatcher::new());
                let mut reducer = TelemetryReducer::new();
                let mut attached_path: Option<PathBuf> = None;
                let mut next_deadline_ms: Option<u64> = None;
                let mut interval =
                    tokio::time::interval(std::time::Duration::from_millis(EE_LOG_POLL_MS));
                loop {
                    interval.tick().await;
                    if cmd_tx_log.is_closed() {
                        break;
                    }
                    let discovered = tel_rx_log
                        .borrow()
                        .telemetry_health
                        .ee_log_path
                        .as_ref()
                        .map(PathBuf::from);
                    let Some(ee_path) = discovered else {
                        continue;
                    };

                    if attached_path.as_ref() != Some(&ee_path) {
                        let w = Arc::clone(&watcher);
                        let p = ee_path.clone();
                        let boot_res =
                            tokio::task::spawn_blocking(move || w.bootstrap_and_seek_eof(&p))
                                .await
                                .ok()
                                .and_then(Result::ok);
                        if let Some(ctx) = boot_res {
                            attached_path = Some(ee_path);
                            let out = reducer.step(TelemetryInput::BootstrapSnapshot {
                                now_ms: clock_log.now_ms(),
                                context: ctx,
                            });
                            next_deadline_ms = out.next_deadline_ms;
                        }
                        continue;
                    }

                    let w = Arc::clone(&watcher);
                    let poll_res = tokio::task::spawn_blocking(move || w.poll_new_lines())
                        .await
                        .ok()
                        .and_then(Result::ok);
                    let Some((lines, truncated)) = poll_res else {
                        continue;
                    };

                    let now_u64 = clock_log.now_ms();
                    let mut events = Vec::new();
                    if truncated {
                        let out = reducer.step(TelemetryInput::FileReset { now_ms: now_u64 });
                        next_deadline_ms = out.next_deadline_ms;
                        events.extend(out.events);
                    }
                    for line in lines {
                        let out = reducer.step(TelemetryInput::FileLine {
                            now_ms: now_u64,
                            line,
                        });
                        next_deadline_ms = out.next_deadline_ms;
                        events.extend(out.events);
                    }
                    if next_deadline_ms.is_some_and(|dl| now_u64 >= dl) {
                        let out = reducer.step(TelemetryInput::Tick { now_ms: now_u64 });
                        next_deadline_ms = out.next_deadline_ms;
                        events.extend(out.events);
                    }

                    for ev in events {
                        match ev.event {
                            GameEventKind::MissionEnded {
                                end_kind: MissionEndKind::Completed,
                                is_hub: false,
                            } => {
                                let ended_at = ev.observed_at_ms as i64;
                                let tx = cmd_tx_log.clone();
                                tracing::debug!(
                                    mission_ended_at_ms = ended_at,
                                    "EE.log EndOfMatch detected; scheduling post-EoM inventory sync"
                                );
                                rt_log.spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(
                                        POST_EOM_SYNC_DELAY_MS,
                                    ))
                                    .await;
                                    let _ = tx.send(AppCommand::HandleMissionEnded {
                                        mission_ended_at_ms: ended_at,
                                        mission_type: None,
                                        location: None,
                                    });
                                });
                            }
                            GameEventKind::LoginCompleted => {
                                let tx = cmd_tx_log.clone();
                                tracing::debug!(
                                    "EE.log LoginCompleted detected; scheduling fast inventory sync"
                                );
                                rt_log.spawn(async move {
                                    tokio::time::sleep(std::time::Duration::from_millis(
                                        LOGIN_SYNC_DELAY_MS,
                                    ))
                                    .await;
                                    let _ = tx.send(AppCommand::HandleLoginCompleted);
                                });
                            }
                            _ => {}
                        }
                    }
                }
            });
        }

        // Dedicated item-icon hydration worker so `EnsureIcons` is never head-of-line blocked
        // behind startup `RefreshWorldState`, Wiki scrapes, `SyncInventoryNow`, or `RefreshCatalog`.
        {
            let icons_in_flight = Arc::new(tokio::sync::Mutex::new(HashSet::<String>::new()));
            let cache_db_icons = Arc::clone(&cache_db);
            let cat_tx_icons = cat_tx.clone();
            let icon_fetcher_worker = icon_fetcher.clone();
            let icon_dir_worker = icon_dir.clone();
            let clock_icons = Arc::clone(&clock);
            let rt_handle_icons = runtime.handle().clone();
            runtime.spawn(async move {
                while let Some(keys) = icon_rx.recv().await {
                    process_ensure_icons_batch(
                        keys,
                        icon_fetcher_worker.as_ref(),
                        &cache_db_icons,
                        &cat_tx_icons,
                        &icons_in_flight,
                        &icon_dir_worker,
                        clock_icons.now_ms() as i64,
                        &rt_handle_icons,
                    )
                    .await;
                }
            });
        }

        // Core orchestrator loop.
        let icon_tx_orch = icon_tx.clone();
        runtime.spawn(async move {
            let mut latest_baseline: Option<NormalizedInventory> = initial_baseline;
            let mut latest_raw_inv: Option<(serde_json::Value, u64)> = initial_raw_inv;
            let mut cached_vendor_weapons: Option<Vec<VendorWeaponOffering>> = None;
            let mut overlay_orch = OverlayOrchestrator::new();
            // Strictly RAM-only PID-scoped Warframe auth token (never written to disk/keyring/logs).
            let mut cached_auth: Option<GameAuthToken> = None;

            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    AppCommand::Trigger(action) => {
                        tracing::debug!(?action, "received trigger command");
                        let mut next = (**status_tx.borrow()).clone();
                        next.last_trigger = Some(action);
                        let _ = status_tx.send(Arc::new(next));

                        let mut next_tel = (**tel_tx.borrow()).clone();
                        next_tel.last_trigger = Some(action);
                        let _ = tel_tx.send(Arc::new(next_tel));

                        if action == TriggerAction::FocusMainWindow {
                            let _ = events_tx.try_send(AppEvent::FocusMainWindow);
                        } else {
                            let _ = events_tx.try_send(AppEvent::TriggerReceived(action));
                        }
                    }
                    AppCommand::Ping { reply } => {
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
                                    let mut next = (**world_tx.borrow()).clone();
                                    next.baro_history =
                                        compute_baro_item_history(&baro_visits, now_u64 as i64);
                                    next.snapshot = snap;
                                    next.auto_dailies = evaluate_auto_dailies(
                                        latest_raw_inv.as_ref().map(|(v, _)| v),
                                        latest_raw_inv.as_ref().map(|(_, ts)| *ts),
                                        &next.snapshot,
                                        now_u64,
                                    );
                                    let live_ids = collect_live_dynamic_ids(&next.snapshot);
                                    if next.dailies.prune_dynamic_progress(&live_ids) {
                                        persist_dailies_state(
                                            &user_db,
                                            &next.dailies,
                                            now_u64 as i64,
                                        );
                                    }
                                    let _ = world_tx.send(Arc::new(next));

                                    let mut tel = (**tel_tx.borrow()).clone();
                                    tel.network_health.offline = false;
                                    let _ = tel_tx.send(Arc::new(tel));
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "world state refresh failed");
                                    world_last_degraded.store(true, Ordering::Relaxed);
                                    last_world_refresh_ms.store(clock.now_ms(), Ordering::Relaxed);
                                    let mut tel = (**tel_tx.borrow()).clone();
                                    tel.network_health.offline = true;
                                    let _ = tel_tx.send(Arc::new(tel));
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
                            let bundle = client.fetch_full_live_catalog(locale).await;

                            let mut hydrated_ok = false;
                            if !bundle.catalog_items.is_empty()
                                || !bundle.catalog_relics.is_empty()
                                || !bundle.arbi_schedule.is_empty()
                            {
                                let db = Arc::clone(&cache_db);
                                let b = bundle.clone();
                                hydrated_ok = tokio::task::spawn_blocking(move || {
                                    db.hydrate_seed_bundle(&b).is_ok()
                                })
                                .await
                                .unwrap_or(false);
                            }

                            if hydrated_ok {
                                let now_i64 = clock.now_ms() as i64;
                                let db_meta = Arc::clone(&cache_db);
                                let _ = tokio::task::spawn_blocking(move || {
                                    db_meta.upsert_sync_meta(&SyncMeta {
                                        source_key: LIVE_CATALOG_SYNC_KEY.to_owned(),
                                        etag: None,
                                        version_hash: Some(LIVE_CATALOG_SCHEMA_VER.to_owned()),
                                        last_fetched_at_ms: now_i64,
                                        expires_at_ms: None,
                                    })
                                })
                                .await;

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
                                    cat_tx.send_modify(|arc| {
                                        let mut next_cat = (**arc).clone();
                                        next_cat.item_count = items.len();
                                        next_cat.relic_count = relics.len();
                                        next_cat.recipe_count = recipes.len();
                                        next_cat.syncing = false;
                                        next_cat.items = Arc::new(items);
                                        next_cat.items_by_path = Arc::new(index);
                                        next_cat.relics = Arc::new(relics);
                                        next_cat.recipes = Arc::new(recipes);
                                        next_cat.recipes_by_path = Arc::new(recipe_index);
                                        *arc = Arc::new(next_cat);
                                    });

                                    if !sched.is_empty() {
                                        let mut next_w = (**world_tx.borrow()).clone();
                                        next_w.arbi_schedule = sched;
                                        let _ = world_tx.send(Arc::new(next_w));
                                    }

                                    let _ = events_tx.try_send(AppEvent::Toast {
                                        title: "Catalog Synced".to_owned(),
                                        body: format!(
                                            "{} items · {} relics · {} recipes",
                                            bundle.catalog_items.len(),
                                            bundle.catalog_relics.len(),
                                            bundle.catalog_recipes.len()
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

                            let mut tel = (**tel_tx.borrow()).clone();
                            tel.network_health.last_catalog_sync_ms = Some(clock.now_ms());
                            let _ = tel_tx.send(Arc::new(tel));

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
                                let mut next = (**world_tx.borrow()).clone();
                                next.baro_history =
                                    compute_baro_item_history(&all, clock.now_ms() as i64);
                                let _ = world_tx.send(Arc::new(next));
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
                        if !safe_mode {
                            let _ = save_toml_atomic(&paths.config_toml(), new_cfg.as_ref());
                        }
                        let mut next = (**cfg_tx.borrow()).clone();
                        next.config = *new_cfg;
                        let _ = cfg_tx.send(Arc::new(next));
                    }
                    AppCommand::SetInventorySource(source) => {
                        let mut next = (**cfg_tx.borrow()).clone();
                        next.config.inventory_source = source;
                        if !safe_mode {
                            let _ = save_toml_atomic(&paths.config_toml(), &next.config);
                        }
                        let _ = cfg_tx.send(Arc::new(next));
                        if source == InventorySource::None {
                            cached_auth = None;
                            let mut tel = (**tel_tx.borrow()).clone();
                            "OptedOut".clone_into(&mut tel.telemetry_health.memory_read_status);
                            let _ = tel_tx.send(Arc::new(tel));
                        } else {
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
                                &inv_tx,
                                &world_tx,
                                &tel_tx,
                                clock.now_ms() as i64,
                            )
                            .await;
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
                            &inv_tx,
                            &world_tx,
                            &tel_tx,
                            clock.now_ms() as i64,
                        )
                        .await;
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
                                        let _ = apply_post_eom_inventory(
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
                                        );
                                        captured_via_heap = true;
                                        break;
                                    }
                                }
                            }
                        }

                        if !captured_via_heap {
                            let prev_baseline = latest_baseline.clone();
                            let now = clock.now_ms() as i64;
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
                                &inv_tx,
                                &world_tx,
                                &tel_tx,
                                now,
                            )
                            .await;
                            if let (Some(base), Some(next_inv)) =
                                (prev_baseline.as_ref(), latest_baseline.as_ref())
                                && is_fresher_inventory(Some(base), next_inv, mission_ended_at_ms)
                                && let Some(mission_run) = diff_inventory_snapshots(
                                    format!("mission-{mission_ended_at_ms}"),
                                    base,
                                    next_inv,
                                    mission_ended_at_ms,
                                    mission_type,
                                    location,
                                    true,
                                )
                            {
                                let _ = user_db.insert_mission_run(&mission_run);
                                let mut runs_snap = (**runs_tx.borrow()).clone();
                                runs_snap.mission_runs.insert(0, mission_run);
                                let _ = runs_tx.send(Arc::new(runs_snap));
                            }
                        }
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
                                &inv_tx,
                                &world_tx,
                                &tel_tx,
                                clock.now_ms() as i64,
                            )
                            .await;
                        }
                    }
                    AppCommand::UpdateOverlayConfig(new_ov) => {
                        if !safe_mode {
                            let _ = save_toml_atomic(&paths.overlay_toml(), new_ov.as_ref());
                        }
                        let mut next = (**cfg_tx.borrow()).clone();
                        next.overlay = *new_ov;
                        let _ = cfg_tx.send(Arc::new(next));
                    }
                    AppCommand::UpdateWorkspaces(new_ws) => {
                        if !safe_mode {
                            let _ = save_toml_atomic(&paths.workspaces_toml(), new_ws.as_ref());
                        }
                        let mut next = (**cfg_tx.borrow()).clone();
                        next.workspaces = *new_ws;
                        let _ = cfg_tx.send(Arc::new(next));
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
                        let mut next = (**world_tx.borrow()).clone();
                        if checked {
                            next.checked_dailies.insert(key);
                        } else {
                            next.checked_dailies.remove(&key);
                        }
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::SetDailyCount {
                        id,
                        period_key,
                        count,
                    } => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.set_count(&id, period_key.as_deref(), count);
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::ToggleDailyHidden { id } => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.toggle_hidden(&id);
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::SetDailyPeriod { id, period } => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.set_period(&id, period);
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::SetDailyTarget { id, target } => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.set_target(&id, target);
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::AddCustomDaily { label, period } => {
                        let mut next = (**world_tx.borrow()).clone();
                        if next.dailies.add_custom(&label, period) {
                            persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                            let _ = world_tx.send(Arc::new(next));
                        }
                    }
                    AppCommand::RemoveCustomDaily { id } => {
                        let mut next = (**world_tx.borrow()).clone();
                        if next.dailies.remove_custom(&id) {
                            persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                            let _ = world_tx.send(Arc::new(next));
                        }
                    }
                    AppCommand::ResetDailyCustomization => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.reset_customization();
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::ToggleDailySectionCollapsed { section } => {
                        let mut next = (**world_tx.borrow()).clone();
                        next.dailies.toggle_collapsed(&section);
                        persist_dailies_state(&user_db, &next.dailies, clock.now_ms() as i64);
                        let _ = world_tx.send(Arc::new(next));
                    }
                    AppCommand::ToggleArbiFavorite { node_id } => {
                        let mut next = (**world_tx.borrow()).clone();
                        if next.favorite_arbi_nodes.contains(&node_id) {
                            next.favorite_arbi_nodes.remove(&node_id);
                            let _ = user_db.delete_pin("favorite_arbi_node", &node_id);
                        } else {
                            let _ = user_db.upsert_pin(
                                "favorite_arbi_node",
                                &node_id,
                                None,
                                clock.now_ms() as i64,
                            );
                            next.favorite_arbi_nodes.insert(node_id);
                        }
                        let _ = world_tx.send(Arc::new(next));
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
                                let existing_binding =
                                    user_db.get_account_binding().ok().flatten();
                                let mismatch = existing_binding.as_ref().is_some_and(|b| {
                                    normalized
                                        .account_id
                                        .as_deref()
                                        .is_some_and(|incoming| incoming != b.account_id)
                                });
                                if mismatch && !force_rebind {
                                    Err("AccountId mismatch: pass force_rebind or use --data-dir for alt accounts".to_owned())
                                } else {
                                    let now = clock.now_ms() as i64;
                                    if let Some(ref acct) = normalized.account_id {
                                        let _ = user_db.upsert_account_binding(&AccountBinding {
                                            account_id: acct.clone(),
                                            display_name: normalized.display_name.clone(),
                                            bound_at_ms: now,
                                            updated_at_ms: now,
                                        });
                                    }
                                    let _ = user_db.save_raw_inventory_snapshot(
                                        &raw_utf8,
                                        normalized.last_inventory_sync_oid.as_deref(),
                                        normalized.sync_at_ms,
                                        &source,
                                        now,
                                    );
                                    let count = normalized.holdings.len();
                                    let _ = user_db.replace_normalized_inventory(&normalized);
                                    let prev_inv = (**inv_tx.borrow()).clone();
                                    let next_inv = Arc::new(InventoryState {
                                        account_binding: user_db
                                            .get_account_binding()
                                            .ok()
                                            .flatten(),
                                        last_sync_ms: Some(now),
                                        holdings: normalized.holdings.clone(),
                                        rivens: normalized.rivens.clone(),
                                        pending_recipes: normalized.pending_recipes.clone(),
                                        syndicates: normalized.syndicates.clone(),
                                        mastery_xp: normalized.mastery_xp.clone(),
                                        currencies: normalized.currencies.clone(),
                                        mastery_extras: normalized.mastery_extras.clone(),
                                        ..prev_inv
                                    });
                                    let sync_at = normalized.sync_at_ms;
                                    latest_baseline = Some(normalized);
                                    let _ = inv_tx.send(next_inv);
                                    if let Ok(parsed_raw) =
                                        serde_json::from_slice::<serde_json::Value>(&raw_utf8)
                                    {
                                        let freshness = if sync_at > 0 {
                                            sync_at as u64
                                        } else {
                                            now.max(0) as u64
                                        };
                                        latest_raw_inv = Some((parsed_raw, freshness));
                                        refresh_world_auto_dailies(
                                            &world_tx,
                                            latest_raw_inv.as_ref(),
                                            now.max(0) as u64,
                                        );
                                    }
                                    Ok(count)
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
                                let run = apply_post_eom_inventory(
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
                                Ok(run)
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
                        let mut next = (**mkt_tx.borrow()).clone();
                        next.authenticated = authenticated;
                        next.market_slug = market_slug;
                        next.presence = presence;
                        next.my_orders = my_orders;
                        next.my_riven_contracts = my_riven_contracts;
                        let _ = mkt_tx.send(Arc::new(next));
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
                            let mut next = (**mkt_tx.borrow()).clone();
                            next.trades = user_db.load_trades().unwrap_or(next.trades);
                            let _ = mkt_tx.send(Arc::new(next));

                            let _ = overlay_orch.step(OverlayInput::EnqueueTradeNotification {
                                trade,
                                now_ms: clock.now_ms(),
                                ttl_ms: 12_000,
                            });
                            let mut tel = (**tel_tx.borrow()).clone();
                            tel.overlay_snapshot = overlay_orch.snapshot();
                            let _ = tel_tx.send(Arc::new(tel));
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
                                let mut next = (**mkt_tx.borrow()).clone();
                                next.incomplete_bulk_intents = user_db
                                    .load_incomplete_bulk_sell_intents()
                                    .map_or(next.incomplete_bulk_intents, |v| v.len());
                                let _ = mkt_tx.send(Arc::new(next));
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
                                let mut next = (**mkt_tx.borrow()).clone();
                                next.my_orders = remote_orders;
                                next.incomplete_bulk_intents = still_pending;
                                let _ = mkt_tx.send(Arc::new(next));
                                (reconciled, still_pending)
                            })
                            .map_err(|e| e.to_string());
                        let _ = reply.send(res);
                    }
                    AppCommand::UpsertMarketAlertRule(rule) => {
                        if user_db.upsert_market_alert_rule(&rule).is_ok() {
                            let mut next = (**alerts_tx.borrow()).clone();
                            next.rules = user_db.list_market_alert_rules().unwrap_or(next.rules);
                            let _ = alerts_tx.send(Arc::new(next));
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
                        let mut tel = (**tel_tx.borrow()).clone();
                        tel.overlay_snapshot = overlay_orch.snapshot();
                        let _ = tel_tx.send(Arc::new(tel));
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
                        let mut tel = (**tel_tx.borrow()).clone();
                        tel.overlay_snapshot = snap.clone();
                        let _ = tel_tx.send(Arc::new(tel));
                        let _ = reply.send(snap);
                    }
                    AppCommand::ToggleOverlayInteractive => {
                        let _ = overlay_orch.step(OverlayInput::ToggleInteractiveUnlock {
                            now_ms: clock.now_ms(),
                        });
                        let mut tel = (**tel_tx.borrow()).clone();
                        tel.overlay_snapshot = overlay_orch.snapshot();
                        let _ = tel_tx.send(Arc::new(tel));
                    }
                    AppCommand::TriggerOverlayPlusRep { reply } => {
                        let effects = overlay_orch.step(OverlayInput::TriggerPlusRep {
                            now_ms: clock.now_ms(),
                        });
                        let msg = effects.into_iter().find_map(|e| match e {
                            OverlayEffect::CopyPlusRepToClipboard { message, .. } => Some(message),
                            _ => None,
                        });
                        let mut tel = (**tel_tx.borrow()).clone();
                        tel.overlay_snapshot = overlay_orch.snapshot();
                        let _ = tel_tx.send(Arc::new(tel));
                        let _ = reply.send(msg);
                    }
                    AppCommand::RecordArbiRun(run) => {
                        if user_db.upsert_arbi_run(&run).is_ok() {
                            let mut next = (**runs_tx.borrow()).clone();
                            next.arbi_runs = user_db.load_arbi_runs().unwrap_or(next.arbi_runs);
                            let _ = runs_tx.send(Arc::new(next));
                        }
                    }
                    AppCommand::RecordPtRun(run) => {
                        if user_db.upsert_pt_run(&run).is_ok() {
                            let mut next = (**runs_tx.borrow()).clone();
                            next.pt_runs = user_db.load_pt_runs().unwrap_or(next.pt_runs);
                            let _ = runs_tx.send(Arc::new(next));
                        }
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
                            let mut next = (**alerts_tx.borrow()).clone();
                            next.notification_log = log;
                            next.unread_count = unread;
                            let _ = alerts_tx.send(Arc::new(next));
                        }
                    }
                    AppCommand::MarkAllNotificationsRead => {
                        let _ = user_db.mark_all_notifications_read();
                        let log = user_db.list_notifications().unwrap_or_default();
                        let mut next = (**alerts_tx.borrow()).clone();
                        next.notification_log = log;
                        next.unread_count = 0;
                        let _ = alerts_tx.send(Arc::new(next));
                    }
                    AppCommand::EnsureIcons(keys) => {
                        let _ = icon_tx_orch.send(keys);
                    }
                    AppCommand::SetQuickSnoozeMinutes(mins) => {
                        let mut next = (**alerts_tx.borrow()).clone();
                        next.health.active_gate_state = mins.map_or_else(
                            || "Active".to_owned(),
                            |m| format!("Quick Snooze ({m}m)"),
                        );
                        let _ = alerts_tx.send(Arc::new(next));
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
                        let mut next = (**inv_tx.borrow()).clone();
                        if next.mastery_plan_pins.contains(&internal_path) {
                            next.mastery_plan_pins.remove(&internal_path);
                            next.mastery_plan_keep_mastered.remove(&internal_path);
                            let _ = user_db.delete_pin("mastery_plan", &internal_path);
                            let _ =
                                user_db.delete_pin("mastery_plan_keep_mastered", &internal_path);
                        } else {
                            let _ = user_db.upsert_pin("mastery_plan", &internal_path, None, now);
                            next.mastery_plan_pins.insert(internal_path.clone());
                            if keep_if_mastered {
                                let _ = user_db.upsert_pin(
                                    "mastery_plan_keep_mastered",
                                    &internal_path,
                                    None,
                                    now,
                                );
                                next.mastery_plan_keep_mastered.insert(internal_path);
                            }
                        }
                        let _ = inv_tx.send(Arc::new(next));
                    }
                    AppCommand::UnpinMasteryPlanItems(paths) => {
                        if !paths.is_empty() {
                            let mut next = (**inv_tx.borrow()).clone();
                            for p in paths {
                                next.mastery_plan_pins.remove(&p);
                                let _ = user_db.delete_pin("mastery_plan", &p);
                            }
                            let _ = inv_tx.send(Arc::new(next));
                        }
                    }
                    AppCommand::RestoreMasteryPlanPins(paths) => {
                        if !paths.is_empty() {
                            let now = clock.now_ms() as i64;
                            let mut next = (**inv_tx.borrow()).clone();
                            for p in paths {
                                let _ = user_db.upsert_pin("mastery_plan", &p, None, now);
                                let _ =
                                    user_db.upsert_pin("mastery_plan_keep_mastered", &p, None, now);
                                next.mastery_plan_pins.insert(p.clone());
                                next.mastery_plan_keep_mastered.insert(p);
                            }
                            let _ = inv_tx.send(Arc::new(next));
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
                            for (idx, slug_raw) in unique.into_iter().enumerate() {
                                if let Ok(slug) = MarketSlug::new(&slug_raw) {
                                    let variant = MarketVariant::new(slug, None, None);
                                    match client
                                        .fetch_top_orders(
                                            &variant,
                                            RequestPriority::P2BackgroundTrickle,
                                        )
                                        .await
                                    {
                                        Ok(snap) => {
                                            let _ = cache_db_h.upsert_price_snapshot(&snap);
                                            market_tx_h.send_modify(|arc| {
                                                let mut next = (**arc).clone();
                                                let mut map = (*next.price_snapshots).clone();
                                                map.insert(
                                                    (
                                                        snap.variant.market_slug.as_str().to_owned(),
                                                        snap.variant.mod_rank,
                                                        snap.variant.subtype.clone(),
                                                    ),
                                                    snap,
                                                );
                                                next.price_snapshots = Arc::new(map);
                                                next.hydrating_prices_done = idx + 1;
                                                *arc = Arc::new(next);
                                            });
                                        }
                                        Err(err) => {
                                            tracing::debug!(slug = %slug_raw, %err, "mastery price hydration skipped");
                                            market_tx_h.send_modify(|arc| {
                                                let mut next = (**arc).clone();
                                                next.hydrating_prices_done = idx + 1;
                                                *arc = Arc::new(next);
                                            });
                                        }
                                    }
                                }
                            }
                            market_tx_h.send_modify(|arc| {
                                let mut next = (**arc).clone();
                                next.hydrating_prices = false;
                                *arc = Arc::new(next);
                            });
                        });
                    }
                    AppCommand::Shutdown => {
                        let _ = user_db.checkpoint_truncate();
                        break;
                    }
                }
            }
        });

        Ok(Self {
            runtime,
            cmd_tx,
            icon_tx,
            status_rx,
            slices,
            events_rx,
            _ipc_guard: ipc_guard,
        })
    }

    /// Primitive 1: Dispatch a typed intent into the background Tokio runtime.
    pub fn dispatch(&self, cmd: AppCommand) {
        if let AppCommand::EnsureIcons(keys) = cmd {
            let _ = self.icon_tx.send(keys);
            return;
        }
        let _ = self.cmd_tx.send(cmd);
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

    /// Execute an off-thread offline `FTS5` Wiki search and deliver the result over a runtime-agnostic
    /// `async_channel::Receiver` so `warmon-ui` stays 100% Tokio-free (`ADR-0001`).
    pub fn search_wiki_async(
        &self,
        mode: WikiSearchMode,
        query: String,
        source_kind: Option<String>,
        hide_vaulted: bool,
    ) -> async_channel::Receiver<WikiSearchResult> {
        let (out_tx, out_rx) = async_channel::bounded(1);
        let (reply_tx, reply_rx) = oneshot::channel();
        let _ = self.cmd_tx.send(AppCommand::SearchWiki {
            mode,
            query,
            source_kind,
            hide_vaulted,
            reply: reply_tx,
        });
        self.runtime.spawn(async move {
            let res = reply_rx.await.unwrap_or_default();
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

fn discover_alecaframe_dat(override_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = override_path {
        let pb = PathBuf::from(p);
        if pb.exists() {
            return Some(pb);
        }
    }
    let mut candidates = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        candidates.push(base.join("AlecaFrame").join("lastData.dat"));
        candidates.push(
            base.join("Overwolf")
                .join("AlecaFrame")
                .join("lastData.dat"),
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        candidates.push(h.join(".local/share/AlecaFrame/lastData.dat"));
    }
    candidates.into_iter().find(|p| p.exists())
}

#[allow(clippy::too_many_arguments)]
async fn perform_inventory_sync(
    cfg: &AppConfig,
    paths: &DataPaths,
    user_db: &Arc<UserDb>,
    process_tracker: &Arc<dyn GameProcessTracker>,
    memory_reader: &Arc<dyn GameMemoryReader>,
    wf_api_client: Option<&WarframeApiClient>,
    cached_auth: &mut Option<GameAuthToken>,
    latest_baseline: &mut Option<warmon_domain::NormalizedInventory>,
    latest_raw_inv: &mut Option<(serde_json::Value, u64)>,
    inv_tx: &watch::Sender<Arc<InventoryState>>,
    world_tx: &watch::Sender<Arc<WorldState>>,
    tel_tx: &watch::Sender<Arc<TelemetryState>>,
    now_ms: i64,
) -> String {
    let set_status = |msg: &str| {
        let mut tel = (**tel_tx.borrow()).clone();
        msg.clone_into(&mut tel.telemetry_health.memory_read_status);
        let _ = tel_tx.send(Arc::new(tel));
    };

    let (raw_bytes, is_alecaframe, source_label): (Vec<u8>, bool, &str) = match cfg.inventory_source
    {
        InventorySource::None => {
            set_status("OptedOut (select a source to enable inventory sync)");
            return "Inventory source is None (choose Live Memory, AlecaFrame, or File)".to_owned();
        }
        InventorySource::AlecaFrame => {
            let Some(dat_path) = discover_alecaframe_dat(cfg.alecaframe_file_path.as_deref())
            else {
                set_status("AlecaFrame lastData.dat not found");
                return "AlecaFrame lastData.dat not found in %LOCALAPPDATA%\\AlecaFrame"
                    .to_owned();
            };
            match std::fs::read(&dat_path) {
                Ok(b) => (b, true, "alecaframe_file"),
                Err(e) => {
                    let msg = format!("Failed to read AlecaFrame file: {e}");
                    set_status(&msg);
                    return msg;
                }
            }
        }
        InventorySource::InventoryFile => {
            let path = cfg
                .inventory_file_path
                .as_deref()
                .map_or_else(|| paths.root().join("inventory.json"), PathBuf::from);
            match std::fs::read(&path) {
                Ok(b) => (b, false, "inventory_file"),
                Err(e) => {
                    let msg = format!("Inventory file not found ({}): {e}", path.display());
                    set_status(&msg);
                    return msg;
                }
            }
        }
        InventorySource::LiveMemory => {
            set_status("Scanning Warframe.x64.exe...");
            let tracker = Arc::clone(process_tracker);
            let pid_opt = tokio::task::spawn_blocking(move || tracker.find_warframe_pid())
                .await
                .ok()
                .flatten();
            let Some(pid) = pid_opt else {
                *cached_auth = None;
                set_status("Waiting for Warframe.x64.exe");
                return "Warframe is not running — launch Warframe and log in to sync".to_owned();
            };
            {
                let mut tel = (**tel_tx.borrow()).clone();
                tel.telemetry_health.game_running = true;
                tel.telemetry_health.game_pid = Some(pid);
                "GameRunning".clone_into(&mut tel.telemetry_health.real_time_status);
                let _ = tel_tx.send(Arc::new(tel));
            }

            if cached_auth.as_ref().is_some_and(|a| a.pid != pid) {
                *cached_auth = None;
            }

            // 1. Obtain RAM-only PID-scoped (accountId, nonce) via strictly read-only memory scan.
            let auth_res = if let Some(ref tok) = *cached_auth {
                Ok(tok.clone())
            } else {
                let reader = Arc::clone(memory_reader);
                match tokio::task::spawn_blocking(move || reader.read_authz(pid)).await {
                    Ok(Ok(tok)) => {
                        *cached_auth = Some(tok.clone());
                        Ok(tok)
                    }
                    Ok(Err(e)) => Err(e),
                    Err(e) => Err(MemoryReadError::Other(e.to_string())),
                }
            };

            match auth_res {
                Ok(tok) => {
                    let Some(api) = wf_api_client else {
                        set_status("WarframeApiClient unavailable");
                        return "WarframeApiClient unavailable".to_owned();
                    };
                    match api.fetch_inventory(&tok.account_id, &tok.nonce).await {
                        Ok(bytes) => (bytes, false, "live_memory"),
                        Err(warmon_network::NetworkError::Upstream {
                            status: 401 | 403, ..
                        }) => {
                            // Nonce rotated — clear RAM cache and rescan once.
                            *cached_auth = None;
                            let reader = Arc::clone(memory_reader);
                            let retry_tok =
                                tokio::task::spawn_blocking(move || reader.read_authz(pid))
                                    .await
                                    .ok()
                                    .and_then(Result::ok);
                            if let Some(fresh) = retry_tok {
                                *cached_auth = Some(fresh.clone());
                                match api.fetch_inventory(&fresh.account_id, &fresh.nonce).await {
                                    Ok(bytes) => (bytes, false, "live_memory"),
                                    Err(e) => {
                                        let msg = format!("DE inventory.php error: {e}");
                                        set_status(&msg);
                                        return msg;
                                    }
                                }
                            } else {
                                set_status("Session nonce expired — waiting for in-game activity");
                                return "Session nonce expired — open Inventory or Arsenal in Warframe and retry"
                                    .to_owned();
                            }
                        }
                        Err(e) => {
                            let msg = format!("DE inventory.php fetch failed: {e}");
                            set_status(&msg);
                            return msg;
                        }
                    }
                }
                Err(auth_err) => {
                    // Fallback: read-only resident heap JSON snapshot scan.
                    let reader = Arc::clone(memory_reader);
                    let heap_res =
                        tokio::task::spawn_blocking(move || reader.read_resident_inventory(pid))
                            .await
                            .ok()
                            .and_then(Result::ok);
                    if let Some(bytes) = heap_res {
                        (bytes, false, "resident_heap")
                    } else {
                        let msg = match auth_err {
                            MemoryReadError::AccessDeniedElevated => {
                                "Access denied: Warframe may be running as Administrator".to_owned()
                            }
                            MemoryReadError::TokenNotFound | MemoryReadError::NotLoggedIn => {
                                "Warframe detected, waiting for login / in-game network sync"
                                    .to_owned()
                            }
                            other => format!("Memory scan: {other}"),
                        };
                        set_status(&msg);
                        return msg;
                    }
                }
            }
        }
    };

    match decode_inventory_payload(&raw_bytes, is_alecaframe) {
        Err(e) => {
            let msg = format!("Inventory decode failed: {e}");
            set_status(&msg);
            msg
        }
        Ok((raw_utf8, normalized)) => {
            let existing_binding = user_db.get_account_binding().ok().flatten();
            let mismatch = existing_binding.as_ref().is_some_and(|b| {
                normalized
                    .account_id
                    .as_deref()
                    .is_some_and(|incoming| incoming != b.account_id)
            });
            if mismatch {
                let msg = "AccountId mismatch (use --data-dir for alt accounts)".to_owned();
                set_status(&msg);
                return msg;
            }
            if let Some(ref acct) = normalized.account_id {
                let _ = user_db.upsert_account_binding(&AccountBinding {
                    account_id: acct.clone(),
                    display_name: normalized.display_name.clone(),
                    bound_at_ms: now_ms,
                    updated_at_ms: now_ms,
                });
            }
            let _ = user_db.save_raw_inventory_snapshot(
                &raw_utf8,
                normalized.last_inventory_sync_oid.as_deref(),
                normalized.sync_at_ms,
                source_label,
                now_ms,
            );
            let holdings_count = normalized.holdings.len();
            let plat = normalized.currencies.platinum;
            let _ = user_db.replace_normalized_inventory(&normalized);
            let prev_inv = (**inv_tx.borrow()).clone();
            let next_inv = Arc::new(InventoryState {
                account_binding: user_db.get_account_binding().ok().flatten(),
                last_sync_ms: Some(now_ms),
                holdings: normalized.holdings.clone(),
                rivens: normalized.rivens.clone(),
                pending_recipes: normalized.pending_recipes.clone(),
                syndicates: normalized.syndicates.clone(),
                mastery_xp: normalized.mastery_xp.clone(),
                currencies: normalized.currencies.clone(),
                mastery_extras: normalized.mastery_extras.clone(),
                ..prev_inv
            });
            let sync_at = normalized.sync_at_ms;
            *latest_baseline = Some(normalized);
            let _ = inv_tx.send(next_inv);
            if let Ok(parsed_raw) = serde_json::from_slice::<serde_json::Value>(&raw_utf8) {
                let freshness = if sync_at > 0 {
                    sync_at as u64
                } else {
                    now_ms.max(0) as u64
                };
                *latest_raw_inv = Some((parsed_raw, freshness));
                refresh_world_auto_dailies(world_tx, latest_raw_inv.as_ref(), now_ms.max(0) as u64);
            }
            let ok_msg = format!("Synced ({holdings_count} holdings · {plat}p)");
            set_status(&ok_msg);
            ok_msg
        }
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

fn refresh_world_auto_dailies(
    world_tx: &watch::Sender<Arc<WorldState>>,
    latest_raw_inv: Option<&(serde_json::Value, u64)>,
    now_ms: u64,
) {
    let mut next = (**world_tx.borrow()).clone();
    next.auto_dailies = evaluate_auto_dailies(
        latest_raw_inv.map(|(v, _)| v),
        latest_raw_inv.map(|(_, ts)| *ts),
        &next.snapshot,
        now_ms,
    );
    let _ = world_tx.send(Arc::new(next));
}

/// Pure freshness check for post-EoM inventory snapshots (`04-inventory-and-telemetry.md §1`).
fn is_fresher_inventory(
    prev: Option<&NormalizedInventory>,
    next: &NormalizedInventory,
    mission_ended_at_ms: i64,
) -> bool {
    match prev {
        Some(base) => {
            let oid_changed = next.last_inventory_sync_oid.is_some()
                && next.last_inventory_sync_oid != base.last_inventory_sync_oid;
            let time_advanced = next.sync_at_ms > base.sync_at_ms;
            oid_changed || time_advanced
        }
        None => next.sync_at_ms == 0 || next.sync_at_ms >= mission_ended_at_ms - 30_000,
    }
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

#[allow(clippy::too_many_arguments)]
fn apply_post_eom_inventory(
    raw_utf8: &[u8],
    next_inv: NormalizedInventory,
    mission_ended_at_ms: i64,
    mission_type: Option<String>,
    location: Option<String>,
    is_approximate: bool,
    user_db: &UserDb,
    latest_baseline: &mut Option<NormalizedInventory>,
    latest_raw_inv: &mut Option<(serde_json::Value, u64)>,
    inv_tx: &watch::Sender<Arc<InventoryState>>,
    world_tx: &watch::Sender<Arc<WorldState>>,
    runs_tx: &watch::Sender<Arc<RunsState>>,
    now_ms: i64,
) -> Option<MissionRun> {
    let run = latest_baseline.as_ref().and_then(|base| {
        diff_inventory_snapshots(
            format!("mission-{mission_ended_at_ms}"),
            base,
            &next_inv,
            mission_ended_at_ms,
            mission_type,
            location,
            is_approximate,
        )
    });

    let _ = user_db.save_raw_inventory_snapshot(
        raw_utf8,
        next_inv.last_inventory_sync_oid.as_deref(),
        next_inv.sync_at_ms,
        "resident_heap",
        now_ms,
    );
    let _ = user_db.replace_normalized_inventory(&next_inv);

    let prev_inv = (**inv_tx.borrow()).clone();
    let inv_state = Arc::new(InventoryState {
        account_binding: user_db.get_account_binding().ok().flatten(),
        last_sync_ms: Some(now_ms),
        holdings: next_inv.holdings.clone(),
        rivens: next_inv.rivens.clone(),
        pending_recipes: next_inv.pending_recipes.clone(),
        syndicates: next_inv.syndicates.clone(),
        mastery_xp: next_inv.mastery_xp.clone(),
        currencies: next_inv.currencies.clone(),
        mastery_extras: next_inv.mastery_extras.clone(),
        ..prev_inv
    });
    let _ = inv_tx.send(inv_state);

    let sync_at = next_inv.sync_at_ms;
    *latest_baseline = Some(next_inv);
    if let Ok(parsed_raw) = serde_json::from_slice::<serde_json::Value>(raw_utf8) {
        let freshness = if sync_at > 0 {
            sync_at as u64
        } else {
            now_ms.max(0) as u64
        };
        *latest_raw_inv = Some((parsed_raw, freshness));
        refresh_world_auto_dailies(world_tx, latest_raw_inv.as_ref(), now_ms.max(0) as u64);
    }

    if let Some(ref mission_run) = run {
        let _ = user_db.insert_mission_run(mission_run);
        let mut runs_snap = (**runs_tx.borrow()).clone();
        runs_snap.mission_runs.insert(0, mission_run.clone());
        let _ = runs_tx.send(Arc::new(runs_snap));
    }
    run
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

/// Preload all indexed icon cache entries whose files currently exist in `icon_dir` using a
/// single `read_dir` scan + single SQLite query so cached item icons render on frame 1.
fn preload_cached_icon_paths(cache_db: &CacheDb, icon_dir: &Path) -> HashMap<String, PathBuf> {
    let Ok(rows) = cache_db.load_all_cached_icons() else {
        return HashMap::new();
    };
    if rows.is_empty() {
        return HashMap::new();
    }
    let existing_files: HashSet<OsString> = std::fs::read_dir(icon_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_file()))
        .map(|e| e.file_name())
        .collect();
    if existing_files.is_empty() {
        return HashMap::new();
    }

    let mut out = HashMap::with_capacity(rows.len());
    for (source_key, sha, ext) in rows {
        let file_name = format!("{sha}.{ext}");
        if existing_files.contains(std::ffi::OsStr::new(&file_name)) {
            out.insert(source_key, icon_dir.join(file_name));
        }
    }
    out
}

/// Atomically merge a batch of resolved icon paths into `CatalogState` via `watch::Sender::send_modify`
/// so concurrent catalog / UI-icon / item-icon updates never overwrite each other.
fn publish_icon_paths(
    cat_tx: &watch::Sender<Arc<CatalogState>>,
    resolved: &mut Vec<(String, PathBuf)>,
) {
    if resolved.is_empty() {
        return;
    }
    let batch = std::mem::take(resolved);
    cat_tx.send_modify(|arc| {
        let mut next_cat = (**arc).clone();
        for (k, p) in batch {
            next_cat.icon_paths.insert(k, p);
        }
        *arc = Arc::new(next_cat);
    });
}

#[allow(clippy::too_many_arguments)]
async fn process_ensure_icons_batch(
    keys: Vec<String>,
    icon_fetcher: Option<&IconFetcher>,
    cache_db: &Arc<CacheDb>,
    cat_tx: &watch::Sender<Arc<CatalogState>>,
    icons_in_flight: &Arc<tokio::sync::Mutex<HashSet<String>>>,
    icon_dir: &Path,
    now_ms: i64,
    rt_handle: &tokio::runtime::Handle,
) {
    let Some(fetcher) = icon_fetcher else {
        return;
    };

    let cat_snap = Arc::clone(&*cat_tx.borrow());
    let mut seen_in_batch = HashSet::with_capacity(keys.len());
    let candidate_keys: Vec<String> = {
        let in_flight = icons_in_flight.lock().await;
        keys.into_iter()
            .filter(|k| {
                seen_in_batch.insert(k.clone())
                    && !cat_snap.icon_paths.contains_key(k)
                    && !in_flight.contains(k)
            })
            .collect()
    };
    if candidate_keys.is_empty() {
        return;
    }

    // Batch-check SQLite in a single transaction on the blocking pool.
    let db_lookup = Arc::clone(cache_db);
    let lookup_keys = candidate_keys.clone();
    let db_hits = tokio::task::spawn_blocking(move || {
        db_lookup
            .lookup_icons_batch(&lookup_keys, now_ms)
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let mut found_cached: Vec<(String, PathBuf)> = Vec::new();
    let mut hit_keys: HashSet<String> = HashSet::with_capacity(db_hits.len());
    for (key, sha, ext) in db_hits {
        let candidate = icon_dir.join(format!("{sha}.{ext}"));
        if candidate.exists() {
            hit_keys.insert(key.clone());
            found_cached.push((key, candidate));
        }
    }

    if !found_cached.is_empty() {
        publish_icon_paths(cat_tx, &mut found_cached);
    }

    let mut to_fetch: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    {
        let mut in_flight = icons_in_flight.lock().await;
        for key in candidate_keys {
            if hit_keys.contains(&key) || in_flight.contains(&key) {
                continue;
            }
            let (tex, thumb) = cat_snap.lookup_icon_sources(&key);
            if tex.is_some() || thumb.is_some() {
                in_flight.insert(key.clone());
                to_fetch.push((key, tex, thumb));
            }
        }
    }

    if to_fetch.is_empty() {
        return;
    }

    let fetcher = fetcher.clone();
    let db = Arc::clone(cache_db);
    let cat_tx_icons = cat_tx.clone();
    let in_flight_ref = Arc::clone(icons_in_flight);
    let icon_dir_batch = icon_dir.to_path_buf();

    rt_handle.spawn(async move {
        let mut set = tokio::task::JoinSet::new();
        for (key, tex, thumb) in to_fetch {
            let f = fetcher.clone();
            let dir = icon_dir_batch.clone();
            set.spawn(async move {
                let res = f
                    .fetch_icon_with_wfm(&dir, tex.as_deref(), None, None, thumb.as_deref())
                    .await
                    .ok()
                    .flatten();
                (key, res)
            });
        }

        let mut pending_publish: Vec<(String, PathBuf)> = Vec::new();
        let mut pending_in_flight_clear: Vec<String> = Vec::new();
        let flush_interval = std::time::Duration::from_millis(ICON_FLUSH_INTERVAL_MS);
        let mut last_flush = tokio::time::Instant::now();

        loop {
            let next_joined = if pending_publish.is_empty() {
                set.join_next().await
            } else {
                let remaining = flush_interval.saturating_sub(last_flush.elapsed());
                tokio::select! {
                    res = set.join_next() => res,
                    () = tokio::time::sleep(remaining) => {
                        publish_icon_paths(&cat_tx_icons, &mut pending_publish);
                        let mut guard = in_flight_ref.lock().await;
                        for k in pending_in_flight_clear.drain(..) {
                            guard.remove(&k);
                        }
                        last_flush = tokio::time::Instant::now();
                        continue;
                    }
                }
            };

            let Some(joined) = next_joined else {
                break;
            };
            let Ok((key, fetched)) = joined else {
                continue;
            };

            if let Some(icon) = fetched {
                let db_rec = Arc::clone(&db);
                let dir_rec = icon_dir_batch.clone();
                let key_rec = key.clone();
                let sha_rec = icon.sha256.clone();
                let ext_rec = icon.ext;
                let byte_size = icon.byte_size;
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(evicted) = db_rec.record_icon_and_evict(
                        &key_rec,
                        &sha_rec,
                        ext_rec,
                        byte_size,
                        now_ms,
                        ICON_CACHE_MAX_BYTES,
                    ) {
                        for (sha, ext) in evicted {
                            let _ = std::fs::remove_file(dir_rec.join(format!("{sha}.{ext}")));
                        }
                    }
                })
                .await;

                pending_publish.push((key.clone(), icon.path));
                pending_in_flight_clear.push(key);

                if pending_publish.len() >= ICON_FLUSH_BATCH_SIZE {
                    publish_icon_paths(&cat_tx_icons, &mut pending_publish);
                    let mut guard = in_flight_ref.lock().await;
                    for k in pending_in_flight_clear.drain(..) {
                        guard.remove(&k);
                    }
                    last_flush = tokio::time::Instant::now();
                }
            } else {
                in_flight_ref.lock().await.remove(&key);
            }
        }

        if !pending_publish.is_empty() {
            publish_icon_paths(&cat_tx_icons, &mut pending_publish);
        }
        if !pending_in_flight_clear.is_empty() {
            let mut guard = in_flight_ref.lock().await;
            for k in pending_in_flight_clear.drain(..) {
                guard.remove(&k);
            }
        }
    });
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

/// Headlessly replay a `.log` or `.log.gz` file through `TelemetryReducer` before GPUI init.
pub fn replay_file(path: &Path) -> Result<ReplaySummary, AppError> {
    use std::io::Read as _;
    use warmon_domain::{TelemetryInput, TelemetryReducer};

    let bytes = std::fs::read(path)?;
    let raw = if path.extension().and_then(|e| e.to_str()) == Some("gz")
        || (bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B)
    {
        let mut decoder = flate2::read::GzDecoder::new(bytes.as_slice());
        let mut out = String::new();
        decoder.read_to_string(&mut out)?;
        out
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut reducer = TelemetryReducer::new();
    let mut events = Vec::new();
    let mut lines_read = 0usize;
    let mut virtual_ms: u64 = 1_000;

    for line in raw.split('\n') {
        lines_read += 1;
        let clean = line.strip_suffix('\r').unwrap_or(line);
        let out = reducer.step(TelemetryInput::FileLine {
            now_ms: virtual_ms,
            line: clean.to_owned(),
        });
        events.extend(out.events);
        if let Some(deadline) = out.next_deadline_ms {
            virtual_ms = virtual_ms.max(deadline);
            events.extend(
                reducer
                    .step(TelemetryInput::Tick { now_ms: virtual_ms })
                    .events,
            );
        }
        virtual_ms += 100;
    }

    let scrubber = PrivacyScrubber::default();
    Ok(ReplaySummary {
        path: scrubber.scrub(&path.to_string_lossy()),
        lines_read,
        events_emitted: events.len(),
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(slices.world.borrow().snapshot.cycles.len(), 5);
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
    }

    #[test]
    fn is_fresher_inventory_detects_sync_oid_or_timestamp_advance() {
        let base = NormalizedInventory {
            last_inventory_sync_oid: Some("oid_a".into()),
            sync_at_ms: 1_000_000,
            ..Default::default()
        };
        let same = base.clone();
        assert!(!is_fresher_inventory(Some(&base), &same, 1_005_000));

        let newer_oid = NormalizedInventory {
            last_inventory_sync_oid: Some("oid_b".into()),
            sync_at_ms: 1_000_000,
            ..Default::default()
        };
        assert!(is_fresher_inventory(Some(&base), &newer_oid, 1_005_000));

        let newer_ts = NormalizedInventory {
            last_inventory_sync_oid: Some("oid_a".into()),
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
        reducer.step(TelemetryInput::BootstrapSnapshot {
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
}
