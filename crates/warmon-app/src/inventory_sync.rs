//! Unified read-only inventory acquisition, monotonic freshness validation, atomic SQLite
//! persistence, post-EoM mission attribution, and KIM/auto-dailies synchronization.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use warmon_domain::{
    AccountBinding, AppConfig, InventorySource, MissionRun, NormalizedInventory,
    decode_inventory_payload, diff_inventory_snapshots, evaluate_auto_dailies,
    extract_kim_account_state,
};
use warmon_network::WarframeApiClient;
use warmon_platform::{GameAuthToken, GameMemoryReader, GameProcessTracker, MemoryReadError};
use warmon_storage::{DataPaths, InventoryCommitParams, UserDb};

use crate::kim_worker::KimWorkerCommand;
use crate::state::{InventoryState, RunsState, TelemetryState, WorldState};

pub(crate) struct AcquiredInventory {
    pub raw_bytes: Vec<u8>,
    pub is_alecaframe: bool,
    pub source_label: &'static str,
    pub fallback_account_id: Option<String>,
}

pub(crate) struct PostEomValidation {
    pub mission_ended_at_ms: i64,
    pub mission_type: Option<String>,
    pub location: Option<String>,
    pub is_approximate: bool,
}

#[derive(Clone)]
pub(crate) struct PendingMissionMeta {
    pub mission_ended_at_ms: i64,
    pub mission_type: Option<String>,
    pub location: Option<String>,
}

pub(crate) fn sync_kim_account_if_changed(
    kim_tx: &mpsc::UnboundedSender<KimWorkerCommand>,
    latest_raw_inv: Option<&(serde_json::Value, u64)>,
    last_synced_ts: &mut Option<u64>,
) {
    let Some((val, ts)) = latest_raw_inv else {
        return;
    };
    if *last_synced_ts == Some(*ts) {
        return;
    }
    *last_synced_ts = Some(*ts);
    let _ = kim_tx.send(KimWorkerCommand::SyncAccount(Arc::new(
        extract_kim_account_state(val),
    )));
}

pub(crate) fn discover_alecaframe_dat(override_path: Option<&str>) -> Option<PathBuf> {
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
pub(crate) async fn acquire_inventory_payload(
    cfg: &AppConfig,
    paths: &DataPaths,
    process_tracker: &Arc<dyn GameProcessTracker>,
    memory_reader: &Arc<dyn GameMemoryReader>,
    wf_api_client: Option<&WarframeApiClient>,
    cached_auth: &mut Option<GameAuthToken>,
    tel_tx: &watch::Sender<Arc<TelemetryState>>,
) -> Result<AcquiredInventory, String> {
    let set_status = |msg: &str| {
        tel_tx.send_modify(|arc| {
            let mut tel = (**arc).clone();
            msg.clone_into(&mut tel.telemetry_health.memory_read_status);
            *arc = Arc::new(tel);
        });
    };

    match cfg.inventory_source {
        InventorySource::None => {
            set_status("OptedOut (select a source to enable inventory sync)");
            Err("Inventory source is None (choose Live Memory, AlecaFrame, or File)".to_owned())
        }
        InventorySource::AlecaFrame => {
            let Some(dat_path) = discover_alecaframe_dat(cfg.alecaframe_file_path.as_deref())
            else {
                set_status("AlecaFrame lastData.dat not found");
                return Err(
                    "AlecaFrame lastData.dat not found in %LOCALAPPDATA%\\AlecaFrame".to_owned(),
                );
            };
            match std::fs::read(&dat_path) {
                Ok(raw_bytes) => Ok(AcquiredInventory {
                    raw_bytes,
                    is_alecaframe: true,
                    source_label: "alecaframe_file",
                    fallback_account_id: cfg.manual_account_id.clone(),
                }),
                Err(e) => {
                    let msg = format!("Failed to read AlecaFrame file: {e}");
                    set_status(&msg);
                    Err(msg)
                }
            }
        }
        InventorySource::InventoryFile => {
            let path = cfg
                .inventory_file_path
                .as_deref()
                .map_or_else(|| paths.root().join("inventory.json"), PathBuf::from);
            match std::fs::read(&path) {
                Ok(raw_bytes) => Ok(AcquiredInventory {
                    raw_bytes,
                    is_alecaframe: false,
                    source_label: "inventory_file",
                    fallback_account_id: cfg.manual_account_id.clone(),
                }),
                Err(e) => {
                    let msg = format!("Inventory file not found ({}): {e}", path.display());
                    set_status(&msg);
                    Err(msg)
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
                return Err(
                    "Warframe is not running — launch Warframe and log in to sync".to_owned(),
                );
            };
            tel_tx.send_modify(|arc| {
                let mut tel = (**arc).clone();
                tel.telemetry_health.game_running = true;
                tel.telemetry_health.game_pid = Some(pid);
                if tel.telemetry_health.real_time_status == "IdleGameClosed" {
                    "GameRunning".clone_into(&mut tel.telemetry_health.real_time_status);
                }
                *arc = Arc::new(tel);
            });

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
                        return Err("WarframeApiClient unavailable".to_owned());
                    };
                    match api.fetch_inventory(&tok.account_id, &tok.nonce).await {
                        Ok(raw_bytes) => Ok(AcquiredInventory {
                            raw_bytes,
                            is_alecaframe: false,
                            source_label: "live_memory",
                            fallback_account_id: Some(tok.account_id),
                        }),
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
                                    Ok(raw_bytes) => Ok(AcquiredInventory {
                                        raw_bytes,
                                        is_alecaframe: false,
                                        source_label: "live_memory",
                                        fallback_account_id: Some(fresh.account_id),
                                    }),
                                    Err(e) => {
                                        let msg = format!("DE inventory.php error: {e}");
                                        set_status(&msg);
                                        Err(msg)
                                    }
                                }
                            } else {
                                set_status("Session nonce expired — waiting for in-game activity");
                                Err(
                                    "Session nonce expired — open Inventory or Arsenal in Warframe and retry"
                                        .to_owned(),
                                )
                            }
                        }
                        Err(e) => {
                            let msg = format!("DE inventory.php fetch failed: {e}");
                            set_status(&msg);
                            Err(msg)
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
                    if let Some(raw_bytes) = heap_res {
                        Ok(AcquiredInventory {
                            raw_bytes,
                            is_alecaframe: false,
                            source_label: "resident_heap",
                            fallback_account_id: None,
                        })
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
                        Err(msg)
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn perform_inventory_sync(
    cfg: &AppConfig,
    paths: &DataPaths,
    user_db: &Arc<UserDb>,
    process_tracker: &Arc<dyn GameProcessTracker>,
    memory_reader: &Arc<dyn GameMemoryReader>,
    wf_api_client: Option<&WarframeApiClient>,
    cached_auth: &mut Option<GameAuthToken>,
    latest_baseline: &mut Option<NormalizedInventory>,
    latest_raw_inv: &mut Option<(serde_json::Value, u64)>,
    pending_mission: &mut Option<PendingMissionMeta>,
    inv_tx: &watch::Sender<Arc<InventoryState>>,
    world_tx: &watch::Sender<Arc<WorldState>>,
    runs_tx: &watch::Sender<Arc<RunsState>>,
    tel_tx: &watch::Sender<Arc<TelemetryState>>,
    now_ms: i64,
) -> String {
    let set_status = |msg: &str| {
        tel_tx.send_modify(|arc| {
            let mut tel = (**arc).clone();
            msg.clone_into(&mut tel.telemetry_health.memory_read_status);
            *arc = Arc::new(tel);
        });
    };

    let acquired = match acquire_inventory_payload(
        cfg,
        paths,
        process_tracker,
        memory_reader,
        wf_api_client,
        cached_auth,
        tel_tx,
    )
    .await
    {
        Ok(a) => a,
        Err(msg) => return msg,
    };

    match decode_inventory_payload(&acquired.raw_bytes, acquired.is_alecaframe) {
        Err(e) => {
            let msg = format!("Inventory decode failed: {e}");
            set_status(&msg);
            msg
        }
        Ok((raw_utf8, normalized)) => {
            let holdings_count = normalized.holdings.len();
            let plat = normalized.currencies.platinum;
            // When a post-EoM mission is pending attribution, reject ineligible/stale snapshots
            // BEFORE committing so they cannot overwrite the baseline used for mission diffing.
            let is_heap = acquired.source_label == "resident_heap";
            let post_eom = if let Some(pm) = pending_mission.as_ref() {
                let fresher = is_fresher_inventory(
                    latest_baseline.as_ref(),
                    &normalized,
                    pm.mission_ended_at_ms,
                );
                let heap_time_ok = !is_heap
                    || (normalized.sync_at_ms >= pm.mission_ended_at_ms - 30_000
                        && latest_baseline
                            .as_ref()
                            .is_none_or(|b| normalized.sync_at_ms > b.sync_at_ms));
                if !fresher || !heap_time_ok {
                    let msg =
                        "Skipped stale inventory snapshot while mission attribution is pending"
                            .to_owned();
                    set_status(&msg);
                    return msg;
                }
                Some(PostEomValidation {
                    mission_ended_at_ms: pm.mission_ended_at_ms,
                    mission_type: pm.mission_type.clone(),
                    location: pm.location.clone(),
                    is_approximate: !is_heap,
                })
            } else {
                None
            };
            let attributed_mission = post_eom.is_some();
            match commit_and_publish_inventory(
                &raw_utf8,
                normalized,
                acquired.source_label,
                acquired.fallback_account_id.as_deref(),
                false,
                false,
                post_eom,
                user_db,
                latest_baseline,
                latest_raw_inv,
                inv_tx,
                world_tx,
                Some(runs_tx),
                now_ms,
            ) {
                Ok(_) => {
                    if attributed_mission {
                        *pending_mission = None;
                    }
                    let ok_msg = format!("Synced ({holdings_count} holdings · {plat}p)");
                    set_status(&ok_msg);
                    ok_msg
                }
                Err(err) => {
                    let msg = format!("Inventory commit failed: {err}");
                    set_status(&msg);
                    msg
                }
            }
        }
    }
}

pub(crate) fn refresh_world_auto_dailies(
    world_tx: &watch::Sender<Arc<WorldState>>,
    latest_raw_inv: Option<&(serde_json::Value, u64)>,
    now_ms: u64,
) {
    world_tx.send_modify(|arc| {
        let mut next = (**arc).clone();
        next.auto_dailies = evaluate_auto_dailies(
            latest_raw_inv.map(|(v, _)| v),
            latest_raw_inv.map(|(_, ts)| *ts),
            &next.snapshot,
            now_ms,
        );
        *arc = Arc::new(next);
    });
}

/// Pure monotonic freshness check for post-EoM inventory snapshots (`04-inventory-and-telemetry.md §1`).
/// Validates 24-char hexadecimal MongoDB ObjectIds and rejects malformed OIDs or older snapshots.
pub(crate) fn is_fresher_inventory(
    prev: Option<&NormalizedInventory>,
    next: &NormalizedInventory,
    mission_ended_at_ms: i64,
) -> bool {
    let next_oid = match next.last_inventory_sync_oid.as_deref() {
        Some(raw) => {
            if warmon_domain::decode_mongo_oid_ms(raw).is_none() {
                return false;
            }
            Some(raw)
        }
        None => None,
    };

    match prev {
        Some(base) => {
            if next.sync_at_ms > 0 && base.sync_at_ms > 0 {
                if next.sync_at_ms < base.sync_at_ms {
                    return false;
                }
                if next.sync_at_ms > base.sync_at_ms {
                    return true;
                }
            }
            let base_oid = base
                .last_inventory_sync_oid
                .as_deref()
                .filter(|raw| warmon_domain::decode_mongo_oid_ms(raw).is_some());
            match (next_oid, base_oid) {
                (Some(n), Some(b)) => n.to_ascii_lowercase() > b.to_ascii_lowercase(),
                (Some(_), None) => true,
                _ => next.sync_at_ms > base.sync_at_ms,
            }
        }
        None => next.sync_at_ms == 0 || next.sync_at_ms >= mission_ended_at_ms - 30_000,
    }
}

/// Unified atomic validation, transactional SQLite commit, and watch publication for every
/// inventory sync, manual import, and post-EoM diff path.
#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_and_publish_inventory(
    raw_utf8: &[u8],
    next_inv: NormalizedInventory,
    source: &str,
    fallback_account_id: Option<&str>,
    force_rebind: bool,
    allow_unidentified_when_bound: bool,
    post_eom: Option<PostEomValidation>,
    user_db: &UserDb,
    latest_baseline: &mut Option<NormalizedInventory>,
    latest_raw_inv: &mut Option<(serde_json::Value, u64)>,
    inv_tx: &watch::Sender<Arc<InventoryState>>,
    world_tx: &watch::Sender<Arc<WorldState>>,
    runs_tx: Option<&watch::Sender<Arc<RunsState>>>,
    now_ms: i64,
) -> Result<Option<MissionRun>, String> {
    let run = if let Some(eom) = post_eom {
        if !is_fresher_inventory(latest_baseline.as_ref(), &next_inv, eom.mission_ended_at_ms) {
            return Err("stale post-EoM inventory snapshot rejected".to_owned());
        }
        match latest_baseline.as_ref() {
            Some(base) => {
                let Some(diffed) = diff_inventory_snapshots(
                    format!("mission-{}", eom.mission_ended_at_ms),
                    base,
                    &next_inv,
                    eom.mission_ended_at_ms,
                    eom.mission_type,
                    eom.location,
                    eom.is_approximate,
                ) else {
                    return Err("post-EoM inventory diff rejected snapshot as stale".to_owned());
                };
                Some(diffed)
            }
            None => None,
        }
    } else {
        None
    };

    let effective_account_id = next_inv.account_id.as_deref().or(fallback_account_id);
    user_db
        .commit_inventory_snapshot(&InventoryCommitParams {
            account_id: effective_account_id,
            display_name: next_inv.display_name.as_deref(),
            allow_bind_if_unbound: true,
            force_rebind,
            allow_unidentified_when_bound,
            raw_json: raw_utf8,
            last_inventory_sync_oid: next_inv.last_inventory_sync_oid.as_deref(),
            sync_at_ms: next_inv.sync_at_ms,
            source,
            captured_at_ms: now_ms,
            normalized: &next_inv,
            mission_run: run.as_ref(),
        })
        .map_err(|e| e.to_string())?;

    let binding = user_db.get_account_binding().ok().flatten();
    publish_normalized_inventory(inv_tx, binding, now_ms, &next_inv);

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

    if let (Some(mission_run), Some(rtx)) = (run.as_ref(), runs_tx) {
        rtx.send_modify(|arc| {
            let mut runs_snap = (**arc).clone();
            runs_snap.mission_runs.insert(0, mission_run.clone());
            *arc = Arc::new(runs_snap);
        });
    }
    Ok(run)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_post_eom_inventory(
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
) -> Result<Option<MissionRun>, String> {
    commit_and_publish_inventory(
        raw_utf8,
        next_inv,
        "resident_heap",
        None,
        false,
        false,
        Some(PostEomValidation {
            mission_ended_at_ms,
            mission_type,
            location,
            is_approximate,
        }),
        user_db,
        latest_baseline,
        latest_raw_inv,
        inv_tx,
        world_tx,
        Some(runs_tx),
        now_ms,
    )
}

/// Atomically merge a committed `NormalizedInventory` into `InventoryState` without overwriting
/// independently updated fields such as `personal_profile` or `mastery_plan_pins`.
pub(crate) fn publish_normalized_inventory(
    inv_tx: &watch::Sender<Arc<InventoryState>>,
    account_binding: Option<AccountBinding>,
    now_ms: i64,
    normalized: &NormalizedInventory,
) {
    inv_tx.send_modify(|arc| {
        let mut next_inv = (**arc).clone();
        next_inv.account_binding = account_binding;
        next_inv.last_sync_ms = Some(now_ms);
        next_inv.holdings.clone_from(&normalized.holdings);
        next_inv.rivens.clone_from(&normalized.rivens);
        next_inv
            .pending_recipes
            .clone_from(&normalized.pending_recipes);
        next_inv.syndicates.clone_from(&normalized.syndicates);
        next_inv.mastery_xp.clone_from(&normalized.mastery_xp);
        next_inv.currencies = normalized.currencies.clone();
        next_inv.mastery_extras = normalized.mastery_extras.clone();
        *arc = Arc::new(next_inv);
    });
}
