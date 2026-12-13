//! Headless WarMon application runtime, Tokio orchestrator, and 3-primitive `AppHandle`.

pub mod card_export;
pub mod diagnostics;
pub mod importers;
pub mod run_archive;
pub mod state;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use warmon_domain::{
    AccountBinding, AppConfig, ArbiRun, BulkSellIntent, MarketAlertRule, MissionRun, MyMarketOrder,
    MyRivenContract, NotificationLogEntry, OverlayConfig, OverlayEffect, OverlayInput,
    OverlayOrchestrator, OverlayRole, OverlaySnapshot, PresenceHold, PrivacyScrubber,
    ProfitTakerRun, SeedBundle, TradeOrderMatch, TradeRecord, TriggerAction, WorkspacesConfig,
    compute_baro_item_history, decode_inventory_payload, diff_inventory_snapshots,
    match_trade_to_orders, offline_world_state, reconcile_in_flight_intents,
};
use warmon_network::{
    CatalogSyncClient, Clock, NetworkHealth, SystemClock, WorldStateClient, parse_wiki_baro_trades,
};
use warmon_platform::ipc::{IpcCommand, IpcServerGuard, SingleInstanceAcquisition};
use warmon_storage::{CacheDb, DataPaths, UserDb, load_toml_or_default, save_toml_atomic};

pub use state::{
    AlertsState, CatalogState, ConfigState, InventoryState, MarketState, NotificationHealth,
    OverlayHealth, RunsState, TelemetryHealth, TelemetryState, WikiSearchMode, WikiSearchResult,
    WorldState,
};

const SYNTHETIC_SEED_FALLBACK: &str =
    include_str!("../../../tests/fixtures/seed/synthetic_seed.json");
const WIKI_RESULT_CAP: usize = 200;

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
    UpdateOverlayConfig(Box<OverlayConfig>),
    UpdateWorkspaces(Box<WorkspacesConfig>),
    ToggleDailyPin {
        key: String,
        checked: bool,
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
    SetQuickSnoozeMinutes(Option<u64>),
    SetWorldPollingActive(bool),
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
                .enable_all()
                .thread_name("warmon-tokio")
                .build()
                .map_err(|e| AppError::Runtime(e.to_string()))?,
        );
        Self::boot_with_runtime(config, runtime, None, None)
    }

    /// Boot the application runtime with profile-scoped single-instance IPC locking.
    ///
    /// Returns `Ok(None)` if another instance already owns `config.data_dir` and has been focused.
    pub fn boot_single_instance(config: &AppBootConfig) -> Result<Option<Self>, AppError> {
        let paths = DataPaths::new(&config.data_dir);
        paths.ensure_dirs()?;

        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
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
                let handle = Self::boot_with_runtime(config, runtime, Some(guard), Some(rx))?;
                Ok(Some(handle))
            }
        }
    }

    fn boot_with_runtime(
        boot_cfg: &AppBootConfig,
        runtime: Arc<tokio::runtime::Runtime>,
        ipc_guard: Option<IpcServerGuard>,
        ipc_rx: Option<mpsc::UnboundedReceiver<IpcCommand>>,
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

        let ocr_assets_ready = check_ocr_assets_present();
        let mut overlay_warnings = Vec::new();
        if !ocr_assets_ready {
            overlay_warnings.push(
                "OCR assets not staged locally — run `cargo xtask stage-assets` to enable ONNX OCR."
                    .to_owned(),
            );
        }

        let initial_inventory = Arc::new(InventoryState {
            account_binding: user_db.get_account_binding()?,
            last_sync_ms: None,
            holdings: user_db.load_holdings()?,
            rivens: user_db.load_rivens()?,
            pending_recipes: user_db.load_pending_recipes()?,
            syndicates: user_db.load_syndicates()?,
            mastery_xp: user_db.load_mastery_xp()?,
            currencies: user_db.load_currencies()?,
        });

        let initial_market = Arc::new(MarketState {
            trades: user_db.load_trades()?,
            daily_wealth: user_db.load_daily_wealth()?,
            incomplete_bulk_intents: user_db.load_incomplete_bulk_sell_intents()?.len(),
            ..Default::default()
        });

        let initial_world = Arc::new(WorldState {
            snapshot: offline_world_state(now_ms),
            arbi_schedule,
            favorite_arbi_nodes,
            baro_history,
            checked_dailies,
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

        let initial_catalog = Arc::new(CatalogState {
            item_count: catalog_items.len(),
            relic_count: catalog_relics.len(),
            recipe_count: catalog_recipes.len(),
            hydrated_from_seed,
            items: catalog_items,
            relics: catalog_relics,
            recipes: catalog_recipes,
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
        let catalog_client = CatalogSyncClient::with_defaults().ok();

        // Core orchestrator loop.
        runtime.spawn(async move {
            let mut world_poll_refs: usize = 0;
            let mut latest_baseline: Option<warmon_domain::NormalizedInventory> = None;
            let mut overlay_orch = OverlayOrchestrator::new();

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
                            world_poll_refs = world_poll_refs.saturating_add(1);
                        } else {
                            world_poll_refs = world_poll_refs.saturating_sub(1);
                        }
                    }
                    AppCommand::RefreshWorldState => {
                        if let Some(ref client) = world_client {
                            match client.fetch().await {
                                Ok((snap, baro_visit)) => {
                                    if let Some(visit) = baro_visit {
                                        let _ = user_db.upsert_baro_visits(&[visit]);
                                    }
                                    let baro_visits =
                                        user_db.load_baro_visits().unwrap_or_default();
                                    let mut next = (**world_tx.borrow()).clone();
                                    next.baro_history = compute_baro_item_history(
                                        &baro_visits,
                                        clock.now_ms() as i64,
                                    );
                                    next.snapshot = snap;
                                    let _ = world_tx.send(Arc::new(next));

                                    let mut tel = (**tel_tx.borrow()).clone();
                                    tel.network_health.offline = false;
                                    let _ = tel_tx.send(Arc::new(tel));
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "world state refresh failed");
                                    let mut tel = (**tel_tx.borrow()).clone();
                                    tel.network_health.offline = true;
                                    let _ = tel_tx.send(Arc::new(tel));
                                }
                            }
                        }
                    }
                    AppCommand::RefreshCatalog => {
                        if let Some(ref client) = catalog_client {
                            if let Ok(Some((sched, _))) = client.fetch_arbi_schedule(None).await {
                                let _ = cache_db.replace_arbi_schedule(&sched);
                                let mut next_w = (**world_tx.borrow()).clone();
                                next_w.arbi_schedule = sched;
                                let _ = world_tx.send(Arc::new(next_w));
                            }
                            let mut tel = (**tel_tx.borrow()).clone();
                            tel.network_health.last_catalog_sync_ms = Some(clock.now_ms());
                            let _ = tel_tx.send(Arc::new(tel));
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
                            let mut next = (**cat_tx.borrow()).clone();
                            if !next.saved_wiki_searches.contains(&trimmed) {
                                next.saved_wiki_searches.insert(0, trimmed);
                            }
                            let _ = cat_tx.send(Arc::new(next));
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
                                    });
                                    latest_baseline = Some(normalized);
                                    let _ = inv_tx.send(next_inv);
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
                                let run = latest_baseline.as_ref().and_then(|base| {
                                    diff_inventory_snapshots(
                                        format!("mission-{mission_ended_at_ms}"),
                                        base,
                                        &next_inv,
                                        mission_ended_at_ms,
                                        mission_type,
                                        location,
                                        false,
                                    )
                                });
                                if let Some(ref mission_run) = run {
                                    let _ = user_db.insert_mission_run(mission_run);
                                    let now = clock.now_ms() as i64;
                                    let _ = user_db.save_raw_inventory_snapshot(
                                        &raw_utf8,
                                        next_inv.last_inventory_sync_oid.as_deref(),
                                        next_inv.sync_at_ms,
                                        "resident_heap",
                                        now,
                                    );
                                    let _ = user_db.replace_normalized_inventory(&next_inv);
                                    latest_baseline = Some(next_inv.clone());

                                    let mut runs_snap = (**runs_tx.borrow()).clone();
                                    runs_snap.mission_runs.insert(0, mission_run.clone());
                                    let _ = runs_tx.send(Arc::new(runs_snap));
                                }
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
                    AppCommand::SetQuickSnoozeMinutes(mins) => {
                        let mut next = (**alerts_tx.borrow()).clone();
                        next.health.active_gate_state = mins.map_or_else(
                            || "Active".to_owned(),
                            |m| format!("Quick Snooze ({m}m)"),
                        );
                        let _ = alerts_tx.send(Arc::new(next));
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
            status_rx,
            slices,
            events_rx,
            _ipc_guard: ipc_guard,
        })
    }

    /// Primitive 1: Dispatch a typed intent into the background Tokio runtime.
    pub fn dispatch(&self, cmd: AppCommand) {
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

    /// Access the underlying Tokio runtime handle (primarily for tests).
    pub fn tokio_handle(&self) -> &tokio::runtime::Handle {
        self.runtime.handle()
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
}
