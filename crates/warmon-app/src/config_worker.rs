//! Single ordered configuration-persistence worker (`config.toml`, `overlay.toml`, `workspaces.toml`).
//!
//! All configuration mutations (UI settings, KIM preferences, main window bounds, overlay layouts,
//! and workspace edits) flow through one sequential channel so concurrent writers can never race,
//! clobber temp files, or overwrite newer changes with stale snapshots, and clean shutdown can
//! await a `Flush` barrier before process exit.

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot, watch};
use warmon_domain::{
    AppConfig, KimOptimizeMode, KimRomanceGroup, OverlayConfig, WindowPresentation,
    WorkspacesConfig,
};
use warmon_storage::{DataPaths, save_toml_atomic};

use crate::AppEvent;
use crate::kim_worker::KimWorkerCommand;
use crate::state::ConfigState;

/// Commands processed sequentially by the single configuration owner.
pub enum ConfigCommand {
    /// Apply an atomic field-level patch to `AppConfig` and persist `config.toml`.
    PatchAppConfig(Box<dyn FnOnce(&mut AppConfig) + Send>),
    /// Replace `AppConfig` (used by legacy `AppCommand::UpdateConfig`) and persist `config.toml`.
    ReplaceAppConfig(Box<AppConfig>),
    /// Persist main window bounds/presentation/display without clobbering other fields.
    SetMainWindowBounds {
        bounds: [i32; 4],
        presentation: WindowPresentation,
        display_uuid: Option<String>,
    },
    /// Persist KIM optimize mode from the KIM worker without racing `config.toml`.
    SetKimOptimizeMode(KimOptimizeMode),
    /// Persist a per-group KIM romance target from the KIM worker without racing `config.toml`.
    SetKimRomanceTarget {
        group: KimRomanceGroup,
        target: Option<String>,
    },
    /// Apply an atomic field-level patch to `OverlayConfig` and persist `overlay.toml`.
    PatchOverlayConfig(Box<dyn FnOnce(&mut OverlayConfig) + Send>),
    /// Persist `overlay.toml` (full replacement).
    UpdateOverlayConfig(Box<OverlayConfig>),
    /// Apply an atomic field-level patch to `WorkspacesConfig` and persist `workspaces.toml`.
    PatchWorkspaces(Box<dyn FnOnce(&mut WorkspacesConfig) + Send>),
    /// Persist `workspaces.toml` (full replacement).
    UpdateWorkspaces(Box<WorkspacesConfig>),
    /// Barrier that replies with `Ok(())` once every prior mutation persisted cleanly, or `Err`
    /// if any persistence operation since the previous flush failed.
    Flush(oneshot::Sender<Result<(), String>>),
}

/// Static dependencies passed into [`spawn_config_worker`].
pub struct ConfigWorkerDeps {
    pub cfg_tx: watch::Sender<Arc<ConfigState>>,
    pub kim_tx: mpsc::UnboundedSender<KimWorkerCommand>,
    pub events_tx: async_channel::Sender<AppEvent>,
    pub paths: DataPaths,
    pub safe_mode: bool,
}

/// Spawn the single ordered configuration persistence worker on `rt` consuming `rx`.
pub fn spawn_config_worker(
    rt: &tokio::runtime::Handle,
    mut rx: mpsc::UnboundedReceiver<ConfigCommand>,
    deps: ConfigWorkerDeps,
) {
    let rt_loop = rt.clone();
    let ConfigWorkerDeps {
        cfg_tx,
        kim_tx,
        events_tx,
        paths,
        safe_mode,
    } = deps;

    rt.spawn(async move {
        let mut pending_flush_err: Option<String> = None;
        while let Some(cmd) = rx.recv().await {
            let persist_res: Result<(), String> = match cmd {
                ConfigCommand::PatchAppConfig(patch) => {
                    let (prev_kim_mode, prev_kim_targets) = {
                        let g = cfg_tx.borrow();
                        (
                            g.config.kim_optimize_mode,
                            g.config.kim_romance_targets.clone(),
                        )
                    };
                    let mut changed = false;
                    cfg_tx.send_if_modified(|arc| {
                        let mut next_cfg = arc.config.clone();
                        patch(&mut next_cfg);
                        if next_cfg == arc.config {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        next.config = next_cfg;
                        *arc = Arc::new(next);
                        changed = true;
                        true
                    });
                    if changed {
                        let cfg_snap = cfg_tx.borrow().config.clone();
                        if cfg_snap.kim_optimize_mode != prev_kim_mode
                            || cfg_snap.kim_romance_targets != prev_kim_targets
                        {
                            let _ = kim_tx.send(KimWorkerCommand::SyncConfig {
                                mode: cfg_snap.kim_optimize_mode,
                                targets: cfg_snap.kim_romance_targets.clone(),
                            });
                        }
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.config_toml(),
                            cfg_snap,
                            "config.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::ReplaceAppConfig(new_cfg) => {
                    let cfg_snap = *new_cfg;
                    let _ = kim_tx.send(KimWorkerCommand::SyncConfig {
                        mode: cfg_snap.kim_optimize_mode,
                        targets: cfg_snap.kim_romance_targets.clone(),
                    });
                    cfg_tx.send_modify(|arc| {
                        let mut next = (**arc).clone();
                        next.config = cfg_snap.clone();
                        *arc = Arc::new(next);
                    });
                    persist_toml_ordered(
                        &rt_loop,
                        safe_mode,
                        paths.config_toml(),
                        cfg_snap,
                        "config.toml",
                        &events_tx,
                    )
                    .await
                }
                ConfigCommand::SetMainWindowBounds {
                    bounds,
                    presentation,
                    display_uuid,
                } => {
                    let changed = cfg_tx.send_if_modified(|arc| {
                        if arc.config.main_window_bounds == Some(bounds)
                            && arc.config.main_window_presentation == presentation
                            && arc.config.main_window_display_uuid == display_uuid
                        {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        next.config.main_window_bounds = Some(bounds);
                        next.config.main_window_presentation = presentation;
                        next.config.main_window_display_uuid = display_uuid;
                        *arc = Arc::new(next);
                        true
                    });
                    if changed {
                        let cfg_snap = cfg_tx.borrow().config.clone();
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.config_toml(),
                            cfg_snap,
                            "config.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::SetKimOptimizeMode(mode) => {
                    let changed = cfg_tx.send_if_modified(|arc| {
                        if arc.config.kim_optimize_mode == mode {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        next.config.kim_optimize_mode = mode;
                        *arc = Arc::new(next);
                        true
                    });
                    let cfg_snap = cfg_tx.borrow().config.clone();
                    let _ = kim_tx.send(KimWorkerCommand::SyncConfig {
                        mode: cfg_snap.kim_optimize_mode,
                        targets: cfg_snap.kim_romance_targets.clone(),
                    });
                    if changed {
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.config_toml(),
                            cfg_snap,
                            "config.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::SetKimRomanceTarget { group, target } => {
                    let changed = cfg_tx.send_if_modified(|arc| {
                        let cur = arc.config.kim_romance_targets.get(&group);
                        if cur == target.as_ref() {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        if let Some(stem) = target {
                            next.config.kim_romance_targets.insert(group, stem);
                        } else {
                            next.config.kim_romance_targets.remove(&group);
                        }
                        *arc = Arc::new(next);
                        true
                    });
                    let cfg_snap = cfg_tx.borrow().config.clone();
                    let _ = kim_tx.send(KimWorkerCommand::SyncConfig {
                        mode: cfg_snap.kim_optimize_mode,
                        targets: cfg_snap.kim_romance_targets.clone(),
                    });
                    if changed {
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.config_toml(),
                            cfg_snap,
                            "config.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::PatchOverlayConfig(patch) => {
                    let mut changed = false;
                    cfg_tx.send_if_modified(|arc| {
                        let mut next_ov = arc.overlay.clone();
                        next_ov.ensure_all_roles();
                        patch(&mut next_ov);
                        if next_ov == arc.overlay {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        next.overlay = next_ov;
                        *arc = Arc::new(next);
                        changed = true;
                        true
                    });
                    if changed {
                        let ov_snap = cfg_tx.borrow().overlay.clone();
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.overlay_toml(),
                            ov_snap,
                            "overlay.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::UpdateOverlayConfig(new_ov) => {
                    let ov_snap = *new_ov;
                    cfg_tx.send_modify(|arc| {
                        let mut next = (**arc).clone();
                        next.overlay = ov_snap.clone();
                        *arc = Arc::new(next);
                    });
                    persist_toml_ordered(
                        &rt_loop,
                        safe_mode,
                        paths.overlay_toml(),
                        ov_snap,
                        "overlay.toml",
                        &events_tx,
                    )
                    .await
                }
                ConfigCommand::PatchWorkspaces(patch) => {
                    let mut changed = false;
                    cfg_tx.send_if_modified(|arc| {
                        let mut next_ws = arc.workspaces.clone();
                        patch(&mut next_ws);
                        if next_ws == arc.workspaces {
                            return false;
                        }
                        let mut next = (**arc).clone();
                        next.workspaces = next_ws;
                        *arc = Arc::new(next);
                        changed = true;
                        true
                    });
                    if changed {
                        let ws_snap = cfg_tx.borrow().workspaces.clone();
                        persist_toml_ordered(
                            &rt_loop,
                            safe_mode,
                            paths.workspaces_toml(),
                            ws_snap,
                            "workspaces.toml",
                            &events_tx,
                        )
                        .await
                    } else {
                        Ok(())
                    }
                }
                ConfigCommand::UpdateWorkspaces(new_ws) => {
                    let ws_snap = *new_ws;
                    cfg_tx.send_modify(|arc| {
                        let mut next = (**arc).clone();
                        next.workspaces = ws_snap.clone();
                        *arc = Arc::new(next);
                    });
                    persist_toml_ordered(
                        &rt_loop,
                        safe_mode,
                        paths.workspaces_toml(),
                        ws_snap,
                        "workspaces.toml",
                        &events_tx,
                    )
                    .await
                }
                ConfigCommand::Flush(reply) => {
                    let outcome = match pending_flush_err.take() {
                        Some(err) => Err(err),
                        None => Ok(()),
                    };
                    let _ = reply.send(outcome);
                    continue;
                }
            };
            if let Err(err) = persist_res {
                pending_flush_err = Some(err);
            }
        }
    });
}

async fn persist_toml_ordered<T: serde::Serialize + Send + 'static>(
    rt: &tokio::runtime::Handle,
    safe_mode: bool,
    path: std::path::PathBuf,
    value: T,
    label: &'static str,
    events_tx: &async_channel::Sender<AppEvent>,
) -> Result<(), String> {
    if safe_mode {
        return Ok(());
    }
    let res = rt
        .spawn_blocking(move || save_toml_atomic(&path, &value))
        .await;
    match res {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => {
            tracing::warn!(file = label, error = %err, "failed to persist configuration file");
            let msg = format!("Could not save {label}: {err}");
            let _ = events_tx.try_send(AppEvent::Toast {
                title: "Settings Save Failed".to_owned(),
                body: msg.clone(),
            });
            Err(msg)
        }
        Err(join_err) => {
            tracing::warn!(file = label, error = %join_err, "config save task aborted");
            Err(format!("config save task aborted for {label}: {join_err}"))
        }
    }
}
