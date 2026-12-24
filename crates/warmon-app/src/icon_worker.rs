//! Dedicated item-icon hydration worker isolating UI icon downloads, content-addressed disk
//! publication, LRU eviction, and revision-ordered `CatalogState` updates from slow network I/O.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use warmon_network::{Clock, ICON_CACHE_MAX_BYTES, IconFetcher};
use warmon_storage::{CacheDb, IconPublishEntry};

use crate::state::CatalogState;
use crate::{ICON_FLUSH_BATCH_SIZE, ICON_FLUSH_INTERVAL_MS};

/// Dependencies injected into [`spawn_icon_worker`].
pub(crate) struct IconWorkerDeps {
    pub cache_db: Arc<CacheDb>,
    pub cat_tx: watch::Sender<Arc<CatalogState>>,
    pub icon_fetcher: Option<IconFetcher>,
    pub icon_dir: PathBuf,
    pub clock: Arc<dyn Clock>,
}

/// Spawn the dedicated item-icon hydration worker consuming `icon_rx`.
pub(crate) fn spawn_icon_worker(
    rt: &tokio::runtime::Handle,
    mut icon_rx: mpsc::UnboundedReceiver<Vec<String>>,
    deps: IconWorkerDeps,
) {
    let rt_handle_icons = rt.clone();
    let icons_in_flight = Arc::new(tokio::sync::Mutex::new(HashSet::<String>::new()));
    let IconWorkerDeps {
        cache_db: cache_db_icons,
        cat_tx: cat_tx_icons,
        icon_fetcher: icon_fetcher_worker,
        icon_dir: icon_dir_worker,
        clock: clock_icons,
    } = deps;
    rt.spawn(async move {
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

/// Preload all indexed icon cache entries whose files currently exist in `icon_dir` using a
/// single `read_dir` scan + single SQLite query so cached item icons render on frame 1.
pub(crate) fn preload_cached_icon_paths(
    cache_db: &CacheDb,
    icon_dir: &Path,
) -> HashMap<String, PathBuf> {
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

/// Atomically merge newly resolved icon paths and prune evicted icon keys in `CatalogState`,
/// gating every per-key mutation on monotonic `revision` so a delayed older batch can never
/// reinsert a path that a newer batch already evicted.
pub(crate) fn publish_and_prune_icon_paths(
    cat_tx: &watch::Sender<Arc<CatalogState>>,
    revision: u64,
    resolved: &mut Vec<(String, PathBuf)>,
    evicted_keys: &[String],
) {
    if resolved.is_empty() && evicted_keys.is_empty() {
        return;
    }
    let batch = std::mem::take(resolved);
    cat_tx.send_modify(|arc| {
        let mut next_cat = (**arc).clone();
        for k in evicted_keys {
            let cur_rev = next_cat.icon_path_revisions.get(k).copied().unwrap_or(0);
            if revision >= cur_rev {
                next_cat.icon_path_revisions.insert(k.clone(), revision);
                next_cat.icon_paths.remove(k);
            }
        }
        for (k, p) in batch {
            let cur_rev = next_cat.icon_path_revisions.get(&k).copied().unwrap_or(0);
            if revision >= cur_rev {
                next_cat.icon_path_revisions.insert(k.clone(), revision);
                next_cat.icon_paths.insert(k, p);
            }
        }
        *arc = Arc::new(next_cat);
    });
}

async fn flush_fetched_icons_batch(
    db: &Arc<CacheDb>,
    icon_dir: &Path,
    cat_tx: &watch::Sender<Arc<CatalogState>>,
    in_flight_ref: &Arc<tokio::sync::Mutex<HashSet<String>>>,
    pending_records: &mut Vec<IconPublishEntry>,
    now_ms: i64,
) {
    if pending_records.is_empty() {
        return;
    }
    let batch = std::mem::take(pending_records);
    let clear_keys: Vec<String> = batch.iter().map(|e| e.source_key.clone()).collect();

    let db_rec = Arc::clone(db);
    let dir_rec = icon_dir.to_path_buf();
    let (revision, mut publish_pairs, evicted_keys) = tokio::task::spawn_blocking(move || {
        match db_rec.publish_icons_batch_and_evict(&dir_rec, &batch, now_ms, ICON_CACHE_MAX_BYTES) {
            Ok(outcome) => (
                outcome.revision,
                outcome.published_paths,
                outcome.evicted_keys,
            ),
            Err(err) => {
                tracing::warn!(%err, "failed to publish and record icon cache batch");
                (0, Vec::new(), Vec::new())
            }
        }
    })
    .await
    .unwrap_or_default();

    publish_and_prune_icon_paths(cat_tx, revision, &mut publish_pairs, &evicted_keys);
    let mut guard = in_flight_ref.lock().await;
    for k in clear_keys {
        guard.remove(&k);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn process_ensure_icons_batch(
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
    let (lookup_rev, db_hits) = tokio::task::spawn_blocking(move || {
        let rev = db_lookup.current_icon_revision();
        let hits = db_lookup
            .lookup_icons_batch(&lookup_keys, now_ms)
            .unwrap_or_default();
        (rev, hits)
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
        publish_and_prune_icon_paths(cat_tx, lookup_rev, &mut found_cached, &[]);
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
            set.spawn(async move {
                let res = f
                    .fetch_icon_bytes_with_wfm(tex.as_deref(), None, None, thumb.as_deref())
                    .await
                    .ok()
                    .flatten();
                (key, res)
            });
        }

        let mut pending_records: Vec<IconPublishEntry> = Vec::new();
        let flush_interval = std::time::Duration::from_millis(ICON_FLUSH_INTERVAL_MS);
        let mut last_flush = tokio::time::Instant::now();

        loop {
            let next_joined = if pending_records.is_empty() {
                set.join_next().await
            } else {
                let remaining = flush_interval.saturating_sub(last_flush.elapsed());
                tokio::select! {
                    res = set.join_next() => res,
                    () = tokio::time::sleep(remaining) => {
                        flush_fetched_icons_batch(
                            &db,
                            &icon_dir_batch,
                            &cat_tx_icons,
                            &in_flight_ref,
                            &mut pending_records,
                            now_ms,
                        )
                        .await;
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
                pending_records.push(IconPublishEntry {
                    source_key: key,
                    sha256: icon.sha256,
                    ext: icon.ext.to_owned(),
                    bytes: icon.bytes,
                });

                if pending_records.len() >= ICON_FLUSH_BATCH_SIZE {
                    flush_fetched_icons_batch(
                        &db,
                        &icon_dir_batch,
                        &cat_tx_icons,
                        &in_flight_ref,
                        &mut pending_records,
                        now_ms,
                    )
                    .await;
                    last_flush = tokio::time::Instant::now();
                }
            } else {
                in_flight_ref.lock().await.remove(&key);
            }
        }

        if !pending_records.is_empty() {
            flush_fetched_icons_batch(
                &db,
                &icon_dir_batch,
                &cat_tx_icons,
                &in_flight_ref,
                &mut pending_records,
                now_ms,
            )
            .await;
        }
    });
}
