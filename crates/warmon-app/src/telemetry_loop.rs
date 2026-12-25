//! Real-time `DebugStreamSource` (`PROTON_LOG=1` / Windows `DBWIN_BUFFER`) and authoritative
//! `EE.log` EOF tailer driving `TelemetryReducer` into KIM telemetry and post-EoM inventory sync.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::sync::{mpsc, watch};
use warmon_domain::{
    BootstrapContext, GameEventKind, MissionEndKind, TelemetryInput, TelemetryReducer,
};
use warmon_network::Clock;
use warmon_platform::{
    DebugStreamSource, FileLogWatcher, LogFileWatcher, read_bootstrap_kim_from_tail,
};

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
        let mut last_game_pid: Option<u32> = None;
        let mut kim_recovery_attempted_for_pid: Option<u32> = None;
        let mut observed_live_kim_for_pid: Option<u32> = None;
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

            let mut events = Vec::new();
            let now_u64 = clock_log.now_ms();

            // Notify reducer on process exit or direct PID replacement so KIM state and uptime
            // deduplication cleanly reset between game sessions.
            if game_pid != last_game_pid {
                if last_game_pid.is_some() {
                    let out = reducer.step(TelemetryInput::ProcessExited { now_ms: now_u64 });
                    next_deadline_ms = out.next_deadline_ms;
                    events.extend(out.events);
                    let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                        KimTelemetryEvent::DialogueClosed,
                    ));
                }
                if let Some(pid) = game_pid {
                    let out = reducer.step(TelemetryInput::ProcessStarted {
                        now_ms: now_u64,
                        pid,
                    });
                    next_deadline_ms = out.next_deadline_ms;
                    events.extend(out.events);
                }
                last_game_pid = game_pid;
            }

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

            // 1. Poll real-time unbuffered OutputDebugString stream + liveness off the async worker.
            let (rt_available, rt_lines) =
                if let Some(stream) = debug_stream.as_ref().map(Arc::clone) {
                    tokio::task::spawn_blocking(move || {
                        let lines = stream.poll_lines();
                        let available = stream.is_available();
                        (available, lines)
                    })
                    .await
                    .unwrap_or((false, Vec::new()))
                } else {
                    (false, Vec::new())
                };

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
            let status_changed = tel_tx_log.send_if_modified(|cur| {
                if cur.telemetry_health.real_time_status == expected_rt_status {
                    return false;
                }
                let mut next = (**cur).clone();
                expected_rt_status.clone_into(&mut next.telemetry_health.real_time_status);
                *cur = Arc::new(next);
                true
            });
            if status_changed {
                tracing::info!(
                    status = expected_rt_status,
                    "real-time telemetry stream status changed"
                );
            }

            if rt_available != last_rt_available {
                last_rt_available = rt_available;
                let out = reducer.step(TelemetryInput::RealTimeStatusChanged {
                    active: rt_available,
                });
                next_deadline_ms = out.next_deadline_ms;
                events.extend(out.events);
            }

            for line in rt_lines {
                let out = reducer.step(TelemetryInput::RealTimeLine {
                    now_ms: now_u64,
                    line,
                });
                next_deadline_ms = out.next_deadline_ms;
                events.extend(out.events);
            }

            // 2. Poll authoritative `EE.log` file watcher (handles full lines & fallback).
            if let Some(ee_path) = discovered {
                if attached_path.as_ref() == Some(&ee_path) {
                    // If `EE.log` attached before PID discovery finished (e.g. via `ee_log_override`),
                    // retry KIM bootstrap recovery once when a running PID first appears and no live
                    // KIM event has been observed yet for this PID.
                    if let Some(pid) = game_pid
                        && kim_recovery_attempted_for_pid != Some(pid)
                        && observed_live_kim_for_pid != Some(pid)
                    {
                        let p = ee_path.clone();
                        let rec = tokio::task::spawn_blocking(move || {
                            let mtime = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok());
                            let proc_start = warmon_platform::process_started_at(pid);
                            if !mtime.is_some_and(|mt| {
                                log_belongs_to_process_session(mt, proc_start, SystemTime::now())
                            }) {
                                return None;
                            }
                            read_bootstrap_kim_from_tail(&p)
                        })
                        .await
                        .ok()
                        .flatten();
                        // Revalidate that the same PID is still running after blocking I/O.
                        let current_pid = tel_rx_log.borrow().telemetry_health.game_pid;
                        if current_pid == Some(pid) {
                            kim_recovery_attempted_for_pid = Some(pid);
                            if let Some(kim) = rec {
                                let validated_stem =
                                    warmon_domain::kim_character_for_convo_id(&kim.convo_id)
                                        .map(|m| m.file_stem);
                                tracing::info!(
                                    recovered_kim = validated_stem.is_some(),
                                    character = validated_stem,
                                    recovered_nodes = kim.visited_nodes.len(),
                                    "recovered active KIM session on delayed PID discovery"
                                );
                                let out = reducer.step(TelemetryInput::BootstrapSnapshot {
                                    now_ms: now_u64,
                                    context: BootstrapContext {
                                        active_kim: Some(kim),
                                        ..Default::default()
                                    },
                                });
                                next_deadline_ms = out.next_deadline_ms;
                                events.extend(out.events);
                            }
                        }
                    }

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
                    let boot_pid = game_pid;
                    let boot_res = tokio::task::spawn_blocking(move || {
                        let mtime = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok());
                        let proc_start = boot_pid.and_then(warmon_platform::process_started_at);
                        let ctx = w.bootstrap_and_seek_eof(&p).ok()?;
                        Some((ctx, mtime, proc_start))
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some((mut ctx, mtime, proc_start)) = boot_res {
                        attached_path = Some(ee_path);
                        let current_pid = tel_rx_log.borrow().telemetry_health.game_pid;
                        let session_valid = current_pid.is_some()
                            && current_pid == boot_pid
                            && mtime.is_some_and(|mt| {
                                log_belongs_to_process_session(mt, proc_start, SystemTime::now())
                            });
                        if session_valid {
                            kim_recovery_attempted_for_pid = current_pid;
                        } else {
                            ctx.active_kim = None;
                        }
                        let validated_stem = ctx
                            .active_kim
                            .as_ref()
                            .and_then(|k| warmon_domain::kim_character_for_convo_id(&k.convo_id))
                            .map(|m| m.file_stem);
                        tracing::info!(
                            recovered_kim = validated_stem.is_some(),
                            character = validated_stem,
                            recovered_nodes =
                                ctx.active_kim.as_ref().map_or(0, |k| k.visited_nodes.len()),
                            "attached EE.log watcher"
                        );
                        let out = reducer.step(TelemetryInput::BootstrapSnapshot {
                            now_ms: now_u64,
                            context: ctx,
                        });
                        next_deadline_ms = out.next_deadline_ms;
                        events.extend(out.events);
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
                    GameEventKind::LogTruncated => {
                        tracing::info!(
                            "EE.log truncated (game restarted); closing active KIM session"
                        );
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueClosed,
                        ));
                    }
                    GameEventKind::KimSessionRecovered(session) => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::SessionRecovered(session),
                        ));
                    }
                    GameEventKind::KimMessengerOpened => {
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::MessengerOpened,
                        ));
                    }
                    GameEventKind::KimDialogueStarted { convo_id } => {
                        if let Some(pid) = game_pid {
                            observed_live_kim_for_pid = Some(pid);
                        }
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
                        if let Some(pid) = game_pid {
                            observed_live_kim_for_pid = Some(pid);
                        }
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::NodeVisited { node_id, handle },
                        ));
                    }
                    GameEventKind::KimChoicesPopulated => {
                        if let Some(pid) = game_pid {
                            observed_live_kim_for_pid = Some(pid);
                        }
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::ChoicesPopulated,
                        ));
                    }
                    GameEventKind::KimDialogueSaved { convo_id } => {
                        if let Some(pid) = game_pid {
                            observed_live_kim_for_pid = Some(pid);
                        }
                        tracing::debug!(convo_id, "KIM dialogue saved");
                        let _ = kim_tx_log.send(KimWorkerCommand::Telemetry(
                            KimTelemetryEvent::DialogueSaved { convo_id },
                        ));
                    }
                    GameEventKind::KimDialogueClosed => {
                        if let Some(pid) = game_pid {
                            observed_live_kim_for_pid = Some(pid);
                        }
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

/// Verify that an `EE.log` file's modification timestamp belongs to the currently running game
/// session rather than an earlier crashed session or stale `ee_log_override` file.
pub(crate) fn log_belongs_to_process_session(
    log_mtime: SystemTime,
    proc_start: Option<SystemTime>,
    now: SystemTime,
) -> bool {
    const START_TOLERANCE: Duration = Duration::from_secs(5);
    const MAX_FALLBACK_AGE: Duration = Duration::from_hours(12);

    if let Some(start) = proc_start {
        log_mtime
            .checked_add(START_TOLERANCE)
            .is_some_and(|adjusted| adjusted >= start)
    } else {
        now.duration_since(log_mtime)
            .is_ok_and(|age| age <= MAX_FALLBACK_AGE)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use warmon_network::SystemClock;

    #[test]
    fn log_belongs_to_process_session_rejects_stale_crashed_session_logs() {
        let now = SystemTime::now();
        let proc_start = now - Duration::from_secs(60);
        let stale_crash_log = now - Duration::from_secs(600);
        let active_log = now - Duration::from_secs(5);

        assert!(
            !log_belongs_to_process_session(stale_crash_log, Some(proc_start), now),
            "log modified before current process start must be rejected"
        );
        assert!(
            log_belongs_to_process_session(active_log, Some(proc_start), now),
            "log modified during current process session must be accepted"
        );
        assert!(
            !log_belongs_to_process_session(now - Duration::from_hours(24), None, now),
            "ancient fallback log without process start time must be rejected"
        );
    }

    #[tokio::test]
    async fn telemetry_loop_recovers_on_delayed_pid_and_closes_on_truncation_or_pid_swap() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ee_log = tmp.path().join("EE.log");
        std::fs::write(
            &ee_log,
            "10.000 Sys [Info]: Starting dialogue EleanorRank3Convo5\r\n\
             12.000 Script [Info]: RetroMessenger.lua: Dialogue: Node 1266, Delay 1.5 Salem\r\n",
        )
        .expect("write ee");

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let (kim_tx, mut kim_rx) = mpsc::unbounded_channel();
        let mut initial_tel = TelemetryState::default();
        // Simulate `ee_log_override` present before PID discovery completes.
        initial_tel.telemetry_health.ee_log_path = Some(ee_log.to_string_lossy().into_owned());
        let (tel_tx, _) = watch::channel(Arc::new(initial_tel));
        let mut cfg_state = ConfigState::default();
        cfg_state.config.dbwin_enabled = false;
        let (cfg_tx, cfg_rx) = watch::channel(Arc::new(cfg_state));

        let rt = tokio::runtime::Handle::current();
        spawn_telemetry_loop(
            &rt,
            TelemetryLoopDeps {
                cmd_tx: cmd_tx.clone(),
                kim_tx,
                tel_tx: tel_tx.clone(),
                cfg_rx,
                clock: Arc::new(SystemClock),
            },
        );

        // Give the loop time to attach while `game_pid == None` (must NOT recover yet).
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(
            kim_rx.try_recv().is_err(),
            "must not recover KIM session while game_pid is None"
        );

        // Delayed PID discovery completes using our live test process PID (whose start time is <= ee_log mtime).
        let live_pid = std::process::id();
        tel_tx.send_modify(|cur| {
            let mut next = (**cur).clone();
            next.telemetry_health.game_running = true;
            next.telemetry_health.game_pid = Some(live_pid);
            *cur = Arc::new(next);
        });

        let recovered = tokio::time::timeout(Duration::from_secs(2), kim_rx.recv())
            .await
            .expect("timeout waiting for recovery")
            .expect("channel open");
        assert!(
            matches!(
                recovered,
                KimWorkerCommand::Telemetry(KimTelemetryEvent::SessionRecovered(ref s))
                    if s.convo_id == "EleanorRank3Convo5" && s.visited_nodes.len() == 1
            ),
            "expected SessionRecovered after delayed PID discovery, got {recovered:?}"
        );

        // Truncating `EE.log` (same-path game restart) must emit DialogueClosed.
        {
            let mut f = std::fs::File::create(&ee_log).expect("truncate");
            f.write_all(b"0.100 Sys [Info]: Restart\r\n")
                .expect("write");
        }
        let closed_trunc = tokio::time::timeout(Duration::from_secs(2), kim_rx.recv())
            .await
            .expect("timeout waiting for truncation close")
            .expect("channel open");
        assert!(
            matches!(
                closed_trunc,
                KimWorkerCommand::Telemetry(KimTelemetryEvent::DialogueClosed)
            ),
            "expected DialogueClosed on EE.log truncation, got {closed_trunc:?}"
        );

        // Direct PID replacement (`Some(live_pid) -> Some(live_pid + 99999)`) must emit DialogueClosed.
        tel_tx.send_modify(|cur| {
            let mut next = (**cur).clone();
            next.telemetry_health.game_pid = Some(live_pid.saturating_add(99_999));
            *cur = Arc::new(next);
        });
        let closed_pid = tokio::time::timeout(Duration::from_secs(2), kim_rx.recv())
            .await
            .expect("timeout waiting for PID swap close")
            .expect("channel open");
        assert!(
            matches!(
                closed_pid,
                KimWorkerCommand::Telemetry(KimTelemetryEvent::DialogueClosed)
            ),
            "expected DialogueClosed on direct PID replacement, got {closed_pid:?}"
        );

        drop(cmd_tx);
        drop(cfg_tx);
    }
}
