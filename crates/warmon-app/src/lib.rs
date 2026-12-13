//! Headless WarMon application runtime, Tokio orchestrator, and 3-primitive `AppHandle`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, watch};
use warmon_domain::{PrivacyScrubber, TriggerAction};
use warmon_network::NetworkHealth;
use warmon_platform::ipc::{IpcCommand, IpcServerGuard, SingleInstanceAcquisition};
use warmon_storage::DataPaths;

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

/// Immutable status snapshot published via `tokio::sync::watch`.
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
    Ping { reply: oneshot::Sender<bool> },
    Shutdown,
}

/// Discrete events pushed from `warmon-app` to the UI via a bounded `async-channel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    FocusMainWindow,
    TriggerReceived(TriggerAction),
    Toast { title: String, body: String },
}

/// Narrow 3-primitive Tokio-to-GPUI bridge (`ADR-0001`).
pub struct AppHandle {
    runtime: Arc<tokio::runtime::Runtime>,
    cmd_tx: mpsc::UnboundedSender<AppCommand>,
    status_rx: watch::Receiver<Arc<AppStatusSnapshot>>,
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
        config: &AppBootConfig,
        runtime: Arc<tokio::runtime::Runtime>,
        ipc_guard: Option<IpcServerGuard>,
        ipc_rx: Option<mpsc::UnboundedReceiver<IpcCommand>>,
    ) -> Result<Self, AppError> {
        let paths = DataPaths::new(&config.data_dir);
        paths.ensure_dirs()?;

        let scrubber = PrivacyScrubber::new(Vec::new(), Vec::new());
        let initial_status = Arc::new(AppStatusSnapshot {
            data_dir: scrubber.scrub(&config.data_dir.to_string_lossy()),
            safe_mode: config.safe_mode,
            network_health: NetworkHealth::default(),
            last_trigger: None,
        });

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<AppCommand>();
        let (status_tx, status_rx) = watch::channel(initial_status);
        let (events_tx, events_rx) = async_channel::bounded::<AppEvent>(128);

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

        // Core orchestrator loop.
        runtime.spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    AppCommand::Trigger(action) => {
                        tracing::debug!(?action, "received trigger command");
                        let mut next = (**status_tx.borrow()).clone();
                        next.last_trigger = Some(action);
                        let _ = status_tx.send(Arc::new(next));
                        if action == TriggerAction::FocusMainWindow {
                            let _ = events_tx.try_send(AppEvent::FocusMainWindow);
                        } else {
                            let _ = events_tx.try_send(AppEvent::TriggerReceived(action));
                        }
                    }
                    AppCommand::Ping { reply } => {
                        let _ = reply.send(true);
                    }
                    AppCommand::Shutdown => break,
                }
            }
        });

        Ok(Self {
            runtime,
            cmd_tx,
            status_rx,
            events_rx,
            _ipc_guard: ipc_guard,
        })
    }

    /// Primitive 1: Dispatch a typed intent into the background Tokio runtime.
    pub fn dispatch(&self, cmd: AppCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Primitive 2: Subscribe to immutable `Arc` status snapshots.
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

/// Send a CLI `warmon trigger <action>` to an already-running WarMon instance for `<data_dir>`.
pub fn send_trigger_sync(data_dir: &Path, action: TriggerAction) -> Result<(), AppError> {
    warmon_platform::ipc::send_command_sync(data_dir, &IpcCommand::Trigger(action))?;
    Ok(())
}

/// Output structure for `warmon replay <path>` (extended with `TelemetryReducer` in M2.1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaySummary {
    pub path: String,
    pub lines_read: usize,
    pub events_emitted: usize,
}

/// Headlessly replay a log or fixture file before GPUI initialization.
pub fn replay_file(path: &Path) -> Result<ReplaySummary, AppError> {
    let raw = std::fs::read_to_string(path)?;
    let lines_read = raw.lines().count();
    let scrubber = PrivacyScrubber::default();
    Ok(ReplaySummary {
        path: scrubber.scrub(&path.to_string_lossy()),
        lines_read,
        events_emitted: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_boot_dispatches_commands_and_publishes_events() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let app = AppHandle::boot_headless(&AppBootConfig {
            data_dir: tmp.path().to_path_buf(),
            safe_mode: true,
        })
        .expect("boot headless");

        assert!(app.status_watch().borrow().safe_mode);

        let (reply_tx, reply_rx) = oneshot::channel();
        app.dispatch(AppCommand::Ping { reply: reply_tx });
        let pong = app.tokio_handle().block_on(reply_rx).expect("pong");
        assert!(pong);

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
}
