//! Real-time `DebugStreamSource` (`PROTON_LOG=1` / Windows `DBWIN_BUFFER`) and authoritative
//! `EE.log` EOF tailer driving `TelemetryReducer` into KIM telemetry and post-EoM inventory sync.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use warmon_domain::{GameEventKind, MissionEndKind, TelemetryInput, TelemetryReducer};
use warmon_network::Clock;
use warmon_platform::{DebugStreamSource, FileLogWatcher, LogFileWatcher};

use crate::kim_worker::KimWorkerCommand;
use crate::state::{ConfigState, TelemetryState};
use crate::{
    AppCommand, EE_LOG_POLL_MS, KimTelemetryEvent, LOGIN_SYNC_DELAY_MS, POST_EOM_SYNC_DELAY_MS,
};

/// Dependencies injected into [`spawn_telemetry_loop`].
pub(crate) struct TelemetryLoopDeps {
    pub cmd_tx: mpsc::UnboundedSender<AppCommand>,
    pub kim_tx: mpsc::UnboundedSender<KimWorkerCommand>,
    pub tel_tx: watch::Sender<Arc<TelemetryState>>,
    pub cfg_rx: watch::Receiver<Arc<ConfigState>>,
    pub clock: Arc<dyn Clock>,
}

/// Spawn the background real-time debug stream + `EE.log` tailing task on `rt`.
pub(crate) fn spawn_telemetry_loop(rt: &tokio::runtime::Handle, deps: TelemetryLoopDeps) {
    let rt_log = rt.clone();
    let TelemetryLoopDeps {
        cmd_tx: cmd_tx_log,
        kim_tx: kim_tx_log,
        tel_tx: tel_tx_log,
        cfg_rx: cfg_rx_log,
        clock: clock_log,
    } = deps;
    let tel_rx_log = tel_tx_log.subscribe();

    rt.spawn(async move {
        let watcher = Arc::new(FileLogWatcher::new());
        let mut reducer = TelemetryReducer::new();
        let mut attached_path: Option<PathBuf> = None;
        let mut active_debug_pid: Option<u32> = None;
        let mut active_dbwin_enabled: bool = false;
        let mut active_proton_override: Option<String> = None;
        let mut debug_stream: Option<Arc<dyn DebugStreamSource>> = None;
        let mut last_rt_available = false;
        let mut next_deadline_ms: Option<u64> = None;
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(EE_LOG_POLL_MS));
        loop {
            interval.tick().await;
            if cmd_tx_log.is_closed() {
                break;
            }
            let (game_pid, discovered) = {
                let t = tel_rx_log.borrow();
                (
                    t.telemetry_health.game_pid,
                    t.telemetry_health.ee_log_path.as_ref().map(PathBuf::from),
                )
            };
            let (dbwin_enabled, proton_override) = {
                let c = cfg_rx_log.borrow();
                (c.config.dbwin_enabled, c.config.proton_log_override.clone())
            };

            // Keep the OS real-time debug stream lifecycle bound to Warframe's PID and restart it
            // whenever telemetry settings change so zero kernel objects (`DBWIN_*`) exist while
            // the game is closed or real-time capture is disabled.
            if game_pid != active_debug_pid
                || dbwin_enabled != active_dbwin_enabled
                || proton_override != active_proton_override
            {
                active_debug_pid = game_pid;
                active_dbwin_enabled = dbwin_enabled;
                active_proton_override.clone_from(&proton_override);
                debug_stream =
                    create_debug_stream(game_pid, dbwin_enabled, proton_override.as_deref());
            }

            let rt_available = debug_stream
                .as_ref()
                .is_some_and(|stream| stream.is_available());
            let expected_rt_status = if game_pid.is_none() {
                "IdleGameClosed"
            } else if !dbwin_enabled {
                "DisabledByConfig"
            } else if rt_available {
                "Active"
            } else if cfg!(target_os = "linux") {
                "UnavailableProtonLogMissing"
            } else {
                "GameRunning"
            };
            tel_tx_log.send_if_modified(|cur| {
                if cur.telemetry_health.real_time_status == expected_rt_status {
                    return false;
                }
                let mut next = (**cur).clone();
                expected_rt_status.clone_into(&mut next.telemetry_health.real_time_status);
                *cur = Arc::new(next);
                true
            });

            let mut events = Vec::new();
            let now_u64 = clock_log.now_ms();

            if rt_available != last_rt_available {
                last_rt_available = rt_available;
                let out = reducer.step(TelemetryInput::RealTimeStatusChanged {
                    active: rt_available,
                });
                next_deadline_ms = out.next_deadline_ms;
                events.extend(out.events);
            }

            // 1. Poll real-time unbuffered OutputDebugString stream first (instant!).
            if let Some(stream) = debug_stream.as_ref().map(Arc::clone) {
                let rt_lines = tokio::task::spawn_blocking(move || stream.poll_lines())
                    .await
                    .unwrap_or_default();
                for line in rt_lines {
                    let out = reducer.step(TelemetryInput::RealTimeLine {
                        now_ms: now_u64,
                        line,
                    });
                    next_deadline_ms = out.next_deadline_ms;
                    events.extend(out.events);
                }
            }

            // 2. Poll authoritative `EE.log` file watcher (handles full lines & fallback).
            if let Some(ee_path) = discovered {
                if attached_path.as_ref() == Some(&ee_path) {
                    let w = Arc::clone(&watcher);
                    let poll_res = tokio::task::spawn_blocking(move || w.poll_new_lines())
                        .await
                        .ok()
                        .and_then(Result::ok);
                    if let Some((lines, truncated)) = poll_res {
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
                    }
                } else {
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
                            now_ms: now_u64,
                            context: ctx,
                        });
                        next_deadline_ms = out.next_deadline_ms;
                    }
                }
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
                    GameEventKind::KimMessengerOpened => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::MessengerOpened,
                        ));
                    }
                    GameEventKind::KimDialogueStarted { convo_id } => {
                        tracing::debug!(
                            convo_id,
                            source = ?ev.source,
                            "KIM dialogue started"
                        );
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueStarted { convo_id },
                        ));
                    }
                    GameEventKind::KimDialogueNodeVisited { node_id, handle } => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::NodeVisited { node_id, handle },
                        ));
                    }
                    GameEventKind::KimChoicesPopulated => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::ChoicesPopulated,
                        ));
                    }
                    GameEventKind::KimDialogueSaved { convo_id } => {
                        tracing::debug!(convo_id, "KIM dialogue saved");
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueSaved { convo_id },
                        ));
                    }
                    GameEventKind::KimDialogueClosed => {
                        tracing::debug!("KIM dialogue/messenger closed");
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueClosed,
                        ));
                    }
                    GameEventKind::GameWindowFocusChanged { focused } => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::GameFocusChanged { focused },
                        ));
                    }
                    GameEventKind::KimDialogueQueued {
                        character,
                        convo_id,
                    } => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueQueued {
                                character,
                                convo_id,
                            },
                        ));
                    }
                    _ => {}
                }
            }
        }
    });
}

fn create_debug_stream(
    pid: Option<u32>,
    enabled: bool,
    proton_log_override: Option<&str>,
) -> Option<Arc<dyn DebugStreamSource>> {
    let pid = pid?;
    if !enabled {
        return None;
    }
    #[cfg(windows)]
    {
        let _ = proton_log_override;
        Some(Arc::new(
            warmon_platform::windows::WindowsDbwinStream::start_when_enabled(true, Some(pid)),
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = pid;
        let override_path = proton_log_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Some(Arc::new(
            warmon_platform::linux::LinuxProtonDebugStream::new_when_enabled(true, override_path),
        ))
    }
}
