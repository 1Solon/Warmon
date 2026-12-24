//! `user.db` embedded SQLite store: forward-only migrations with pre-migration backup,
//! WAL pragmas, online backup API, and repositories for irreplaceable single-account data.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension, backup::Backup, params};
use sha2::{Digest, Sha256};
use warmon_domain::{
    AccountBinding, BaroVisit, BaroVisitItem, BulkSellIntent, CodexScanEntry, CurrencyBalances,
    DailyWealthSnapshot, ImportBatch, InternalPath, IntrinsicsProgress, InventoryHolding,
    MarketAlertHit, MarketAlertRule, MarketSlug, MarketVariant, MasteryXpRecord, MissionRun,
    MissionRunItem, NormalizedInventory, NotificationLogEntry, OrderIntentState, OwnedRiven,
    PendingRecipe, PersonalProfileSummary, PriceHistoryDay, StarChartProgress, SyndicateStanding,
    TradeDirection, TradeItemLine, TradeOrderMatch, TradeRecord,
};

use crate::StorageError;

/// Parameters for [`UserDb::commit_inventory_snapshot`], bundling account binding validation,
/// raw snapshot rotation, normalized inventory replacement, and optional mission persistence
/// inside one atomic SQLite transaction.
pub struct InventoryCommitParams<'a> {
    pub account_id: Option<&'a str>,
    pub display_name: Option<&'a str>,
    pub allow_bind_if_unbound: bool,
    /// When `true`, an existing mismatched `account_binding` is rebound inside the same transaction.
    pub force_rebind: bool,
    /// When `false`, snapshots lacking an `account_id` are rejected if the profile is already bound.
    pub allow_unidentified_when_bound: bool,
    pub raw_json: &'a [u8],
    pub last_inventory_sync_oid: Option<&'a str>,
    pub sync_at_ms: i64,
    pub source: &'a str,
    pub captured_at_ms: i64,
    pub normalized: &'a NormalizedInventory,
    pub mission_run: Option<&'a MissionRun>,
}

pub const CURRENT_USER_SCHEMA_VERSION: u32 = 3;

struct UserMigration {
    version: u32,
    sql: &'static str,
}

const USER_MIGRATIONS: &[UserMigration] = &[
    UserMigration {
        version: 1,
        sql: include_str!("../migrations/user/0001_init.sql"),
    },
    UserMigration {
        version: 2,
        sql: include_str!("../migrations/user/0002_import_audit_index.sql"),
    },
    UserMigration {
        version: 3,
        sql: include_str!("../migrations/user/0003_drop_run_analysis.sql"),
    },
];

/// Thread-safe handle to `user.db` (serialized writer + optional read-only pool), holding a
/// shared OS profile lock so backup restoration cannot replace `user.db` while open.
pub struct UserDb {
    path: Option<PathBuf>,
    writer: Mutex<Connection>,
    _profile_lock: Option<File>,
}

/// Acquire a shared OS lock on `<profile_dir>/.profile.lock` honored by both `UserDb::open` and
/// exclusive profile maintenance/restore operations.
pub(crate) fn acquire_profile_shared_lock(profile_dir: &Path) -> Result<File, StorageError> {
    fs::create_dir_all(profile_dir)?;
    let lock_path = profile_dir.join(".profile.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(StorageError::Schema(
            "profile is exclusively locked by an active backup restore or maintenance operation"
                .into(),
        )),
        Err(TryLockError::Error(err)) => Err(StorageError::Io(err)),
    }
}

/// Acquire an exclusive OS lock on `<profile_dir>/.profile.lock` for backup restore/maintenance,
/// failing immediately if any `UserDb` instance or another maintenance operation holds the lock.
pub(crate) fn acquire_profile_exclusive_lock(profile_dir: &Path) -> Result<File, StorageError> {
    fs::create_dir_all(profile_dir)?;
    let lock_path = profile_dir.join(".profile.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(StorageError::Schema(
            "cannot acquire exclusive profile lock while WarMon database or another restore is open"
                .into(),
        )),
        Err(TryLockError::Error(err)) => Err(StorageError::Io(err)),
    }
}

impl UserDb {
    /// Open or create a file-backed `user.db`, acquiring a shared profile lock and running
    /// forward-only migrations with automatic pre-migration backup (`user.db.bak-v<old>`).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let path = path.into();
        let profile_lock = if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            Some(acquire_profile_shared_lock(parent)?)
        } else {
            None
        };
        let conn = Connection::open(&path)?;
        apply_user_pragmas(&conn, true)?;
        run_migrations(&conn, Some(&path))?;
        Ok(Self {
            path: Some(path),
            writer: Mutex::new(conn),
            _profile_lock: profile_lock,
        })
    }

    /// Open an in-memory `user.db` with production migrations (for headless tests).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        apply_user_pragmas(&conn, false)?;
        run_migrations(&conn, None)?;
        Ok(Self {
            path: None,
            writer: Mutex::new(conn),
            _profile_lock: None,
        })
    }

    fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        self.writer
            .lock()
            .map_err(|_| StorageError::Schema("user.db mutex poisoned".into()))
    }

    /// Open a dedicated `SQLITE_OPEN_READ_ONLY` connection (for parallel read queries on file DBs).
    pub fn open_reader(&self) -> Result<Connection, StorageError> {
        let Some(ref path) = self.path else {
            return Err(StorageError::Schema(
                "read-only pool connections require file-backed user.db".into(),
            ));
        };
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(conn)
    }

    /// Current `PRAGMA user_version`.
    pub fn schema_version(&self) -> Result<u32, StorageError> {
        let conn = self.lock_conn()?;
        let v: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        Ok(v)
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` before clean shutdown.
    pub fn checkpoint_truncate(&self) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(())
    }

    /// Snapshot live `user.db` cleanly to `dest_path` using SQLite Online Backup API.
    pub fn backup_to(&self, dest_path: &Path) -> Result<(), StorageError> {
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let src = self.lock_conn()?;
        let mut dst = Connection::open(dest_path)?;
        let backup = Backup::new(&src, &mut dst)?;
        backup.run_to_completion(64, Duration::from_millis(5), None)?;
        Ok(())
    }

    /// Verify `PRAGMA quick_check` and `user_version <= CURRENT_USER_SCHEMA_VERSION` on a candidate file.
    pub fn verify_candidate_file(path: &Path) -> Result<u32, StorageError> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let check: String = conn.pragma_query_value(None, "quick_check", |r| r.get(0))?;
        if !check.eq_ignore_ascii_case("ok") {
            return Err(StorageError::Schema(format!(
                "PRAGMA quick_check failed: {check}"
            )));
        }
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > CURRENT_USER_SCHEMA_VERSION {
            return Err(StorageError::Schema(format!(
                "backup schema version {version} is newer than supported v{CURRENT_USER_SCHEMA_VERSION}"
            )));
        }
        Ok(version)
    }

    // ---- Account Binding ----

    pub fn get_account_binding(&self) -> Result<Option<AccountBinding>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT account_id, display_name, bound_at_ms, updated_at_ms FROM account_binding WHERE id = 1",
            [],
            |row| {
                Ok(AccountBinding {
                    account_id: row.get(0)?,
                    display_name: row.get(1)?,
                    bound_at_ms: row.get(2)?,
                    updated_at_ms: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_account_binding(&self, binding: &AccountBinding) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO account_binding (id, account_id, display_name, bound_at_ms, updated_at_ms)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               account_id = excluded.account_id,
               display_name = COALESCE(excluded.display_name, account_binding.display_name),
               updated_at_ms = excluded.updated_at_ms",
            params![
                binding.account_id,
                binding.display_name,
                binding.bound_at_ms,
                binding.updated_at_ms
            ],
        )?;
        Ok(())
    }

    // ---- Inventory Baseline & Normalized Tables ----

    pub fn save_raw_inventory_snapshot(
        &self,
        raw_json: &[u8],
        last_inventory_sync_oid: Option<&str>,
        sync_at_ms: i64,
        source: &str,
        captured_at_ms: i64,
    ) -> Result<String, StorageError> {
        let sha = hex::encode(Sha256::digest(raw_json));
        let compressed = zstd::stream::encode_all(raw_json, 3)
            .map_err(|e| StorageError::Schema(format!("zstd compress inventory failed: {e}")))?;
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;

        // Promote existing `latest` -> `previous`.
        tx.execute(
            "DELETE FROM inventory_raw_snapshots WHERE slot = 'previous'",
            [],
        )?;
        tx.execute(
            "UPDATE inventory_raw_snapshots SET slot = 'previous' WHERE slot = 'latest'",
            [],
        )?;
        tx.execute(
            "INSERT INTO inventory_raw_snapshots (slot, raw_json_zstd, last_inventory_sync_oid, sync_at_ms, sha256, source, captured_at_ms)
             VALUES ('latest', ?1, ?2, ?3, ?4, ?5, ?6)",
            params![compressed, last_inventory_sync_oid, sync_at_ms, sha, source, captured_at_ms],
        )?;
        tx.commit()?;
        Ok(sha)
    }

    pub fn load_latest_raw_inventory(
        &self,
    ) -> Result<Option<(Vec<u8>, i64, String)>, StorageError> {
        let Some((raw, sync_at_ms, _captured_at_ms, sha)) =
            self.load_latest_raw_inventory_with_capture()?
        else {
            return Ok(None);
        };
        Ok(Some((raw, sync_at_ms, sha)))
    }

    #[allow(clippy::type_complexity)]
    pub fn load_latest_raw_inventory_with_capture(
        &self,
    ) -> Result<Option<(Vec<u8>, i64, i64, String)>, StorageError> {
        let conn = self.lock_conn()?;
        let row: Option<(Vec<u8>, i64, i64, String)> = conn
            .query_row(
                "SELECT raw_json_zstd, sync_at_ms, captured_at_ms, sha256 FROM inventory_raw_snapshots WHERE slot = 'latest'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((blob, sync_at_ms, captured_at_ms, sha)) = row else {
            return Ok(None);
        };
        let raw = zstd::stream::decode_all(blob.as_slice())
            .map_err(|e| StorageError::Schema(format!("zstd decompress inventory failed: {e}")))?;
        Ok(Some((raw, sync_at_ms, captured_at_ms, sha)))
    }

    /// Atomically validate account binding, rotate raw inventory snapshots, replace normalized
    /// inventory tables, and optionally insert a post-mission run in a single transaction.
    pub fn commit_inventory_snapshot(
        &self,
        commit: &InventoryCommitParams<'_>,
    ) -> Result<String, StorageError> {
        let sha = hex::encode(Sha256::digest(commit.raw_json));
        let compressed = zstd::stream::encode_all(commit.raw_json, 3)
            .map_err(|e| StorageError::Schema(format!("zstd compress inventory failed: {e}")))?;

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT account_id FROM account_binding WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?;

        let incoming_aid = commit
            .account_id
            .map(str::trim)
            .filter(|aid| !aid.is_empty());

        match (existing, incoming_aid) {
            (Some(bound), Some(aid)) if !bound.eq_ignore_ascii_case(aid) => {
                if commit.force_rebind {
                    tx.execute(
                        "UPDATE account_binding
                         SET account_id = ?1, display_name = ?2, bound_at_ms = ?3, updated_at_ms = ?3
                         WHERE id = 1",
                        params![aid, commit.display_name, commit.sync_at_ms],
                    )?;
                } else {
                    // Never interpolate raw account IDs into error messages (may be logged).
                    return Err(StorageError::Schema(
                        "AccountId mismatch: pass force_rebind or use --data-dir for alt accounts"
                            .into(),
                    ));
                }
            }
            (Some(_), Some(_)) => {
                if let Some(name) = commit.display_name {
                    tx.execute(
                        "UPDATE account_binding
                         SET display_name = COALESCE(?1, display_name), updated_at_ms = ?2
                         WHERE id = 1",
                        params![name, commit.sync_at_ms],
                    )?;
                }
            }
            (None, Some(aid)) if commit.allow_bind_if_unbound => {
                tx.execute(
                    "INSERT INTO account_binding (id, account_id, display_name, bound_at_ms, updated_at_ms)
                     VALUES (1, ?1, ?2, ?3, ?4)",
                    params![aid, commit.display_name, commit.sync_at_ms, commit.sync_at_ms],
                )?;
            }
            (Some(_), None) if !commit.allow_unidentified_when_bound => {
                return Err(StorageError::Schema(
                    "unidentified inventory snapshot rejected on bound profile".into(),
                ));
            }
            _ => {}
        }

        tx.execute(
            "DELETE FROM inventory_raw_snapshots WHERE slot = 'previous'",
            [],
        )?;
        tx.execute(
            "UPDATE inventory_raw_snapshots SET slot = 'previous' WHERE slot = 'latest'",
            [],
        )?;
        tx.execute(
            "INSERT INTO inventory_raw_snapshots (slot, raw_json_zstd, last_inventory_sync_oid, sync_at_ms, sha256, source, captured_at_ms)
             VALUES ('latest', ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                compressed,
                commit.last_inventory_sync_oid,
                commit.sync_at_ms,
                sha,
                commit.source,
                commit.captured_at_ms
            ],
        )?;

        write_normalized_inventory_in_tx(&tx, commit.normalized)?;

        if let Some(run) = commit.mission_run {
            write_mission_run_in_tx(&tx, run)?;
        }

        tx.commit()?;
        Ok(sha)
    }

    /// Replace all normalized inventory tables atomically inside a single transaction.
    pub fn replace_normalized_inventory(
        &self,
        inv: &NormalizedInventory,
    ) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        write_normalized_inventory_in_tx(&tx, inv)?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_holdings(&self) -> Result<Vec<InventoryHolding>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT internal_path, item_oid, category, mod_rank, subtype, quantity, xp, forma_count, polarized, equipped, extra_json
             FROM inventory_holdings ORDER BY internal_path, mod_rank",
        )?;
        let rows = stmt.query_map([], |r| {
            let path: String = r.get(0)?;
            let extra_raw: Option<String> = r.get(10)?;
            let extra = extra_raw
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or(serde_json::Value::Null);
            Ok(InventoryHolding {
                internal_path: InternalPath::normalize_lossy(&path),
                item_oid: r.get(1)?,
                category: r.get(2)?,
                mod_rank: r.get(3)?,
                subtype: r.get(4)?,
                quantity: r.get(5)?,
                xp: r.get(6)?,
                forma_count: r.get(7)?,
                polarized: r.get(8)?,
                equipped: r.get::<_, i32>(9)? != 0,
                extra,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn load_currencies(&self) -> Result<CurrencyBalances, StorageError> {
        let conn = self.lock_conn()?;
        Ok(conn
            .query_row(
                "SELECT platinum, regular_credits, endo, ducats, aya, vitus_essence, updated_at_ms FROM inventory_currencies WHERE id = 1",
                [],
                |r| {
                    Ok(CurrencyBalances {
                        platinum: r.get(0)?,
                        regular_credits: r.get(1)?,
                        endo: r.get(2)?,
                        ducats: r.get(3)?,
                        aya: r.get(4)?,
                        vitus_essence: r.get(5)?,
                        updated_at_ms: r.get(6)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub fn load_rivens(&self) -> Result<Vec<OwnedRiven>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT item_oid, internal_path, compat_path, weapon_slug, polarity, mastery_req, rerolls, mod_rank, is_veiled, challenge_json, fingerprint_raw, buffs_json, curse_json, seed_u64_text, extra_json
             FROM inventory_rivens",
        )?;
        let rows = stmt.query_map([], |r| {
            let path: String = r.get(1)?;
            let compat: Option<String> = r.get(2)?;
            let extra_raw: Option<String> = r.get(14)?;
            Ok(OwnedRiven {
                item_oid: r.get(0)?,
                internal_path: InternalPath::normalize_lossy(&path),
                compat_path: compat.map(|s| InternalPath::normalize_lossy(&s)),
                weapon_slug: r.get(3)?,
                polarity: r.get(4)?,
                mastery_req: r.get(5)?,
                rerolls: r.get(6)?,
                mod_rank: r.get(7)?,
                is_veiled: r.get::<_, i32>(8)? != 0,
                challenge_json: r.get(9)?,
                fingerprint_raw: r.get(10)?,
                buffs_json: r.get(11)?,
                curse_json: r.get(12)?,
                seed_u64_text: r.get(13)?,
                extra: extra_raw
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn load_pending_recipes(&self) -> Result<Vec<PendingRecipe>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT item_oid, internal_path, completion_at_ms FROM inventory_pending_recipes ORDER BY completion_at_ms ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let p: String = r.get(1)?;
            Ok(PendingRecipe {
                item_oid: r.get(0)?,
                internal_path: InternalPath::normalize_lossy(&p),
                completion_at_ms: r.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn load_syndicates(&self) -> Result<Vec<SyndicateStanding>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT syndicate_tag, standing, title_rank, daily_cap_remaining FROM inventory_syndicates",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SyndicateStanding {
                syndicate_tag: r.get(0)?,
                standing: r.get(1)?,
                title_rank: r.get(2)?,
                daily_cap_remaining: r.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn load_mastery_xp(&self) -> Result<Vec<MasteryXpRecord>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT internal_path, xp, mastered, helminth_subsumed, gilded FROM inventory_mastery_xp",
        )?;
        let rows = stmt.query_map([], |r| {
            let p: String = r.get(0)?;
            Ok(MasteryXpRecord {
                internal_path: InternalPath::normalize_lossy(&p),
                xp: r.get(1)?,
                mastered: r.get::<_, i32>(2)? != 0,
                helminth_subsumed: r.get::<_, i32>(3)? != 0,
                gilded: r.get::<_, i32>(4)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Personal Profile & Codex State (`getProfileViewingData.php`) ----

    pub fn save_personal_profile(
        &self,
        profile: &PersonalProfileSummary,
        raw_profile_bytes: Option<&[u8]>,
    ) -> Result<(), StorageError> {
        let star_chart_json = serde_json::to_string(&profile.star_chart)?;
        let intrinsics_json = serde_json::to_string(&profile.intrinsics)?;
        let codex_scans_json = serde_json::to_string(&profile.codex_scans)?;
        let meta_json = serde_json::to_string(&serde_json::json!({
            "display_name": profile.display_name,
            "mastery_rank": profile.mastery_rank,
        }))?;
        let raw_zstd = match raw_profile_bytes {
            Some(bytes) if !bytes.is_empty() => {
                Some(zstd::stream::encode_all(bytes, 3).map_err(|e| {
                    StorageError::Schema(format!("zstd compress personal profile failed: {e}"))
                })?)
            }
            _ => None,
        };
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO profile_codex_state
             (id, account_id, fetched_at_ms, star_chart_json, intrinsics_json, codex_scans_json, loadouts_json, raw_profile_zstd)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
               account_id = excluded.account_id,
               fetched_at_ms = excluded.fetched_at_ms,
               star_chart_json = excluded.star_chart_json,
               intrinsics_json = excluded.intrinsics_json,
               codex_scans_json = excluded.codex_scans_json,
               loadouts_json = excluded.loadouts_json,
               raw_profile_zstd = COALESCE(excluded.raw_profile_zstd, profile_codex_state.raw_profile_zstd)",
            params![
                profile.account_id,
                profile.synced_at_ms,
                star_chart_json,
                intrinsics_json,
                codex_scans_json,
                meta_json,
                raw_zstd,
            ],
        )?;
        Ok(())
    }

    pub fn load_personal_profile(&self) -> Result<Option<PersonalProfileSummary>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT account_id, fetched_at_ms, star_chart_json, intrinsics_json, codex_scans_json, loadouts_json
             FROM profile_codex_state WHERE id = 1",
            [],
            |r| {
                let account_id: String = r.get(0)?;
                let synced_at_ms: i64 = r.get(1)?;
                let star_chart_raw: Option<String> = r.get(2)?;
                let intrinsics_raw: Option<String> = r.get(3)?;
                let codex_raw: Option<String> = r.get(4)?;
                let meta_raw: Option<String> = r.get(5)?;
                let star_chart: StarChartProgress = star_chart_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let intrinsics: IntrinsicsProgress = intrinsics_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let codex_scans: Vec<CodexScanEntry> = codex_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let meta: serde_json::Value = meta_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or(serde_json::Value::Null);
                let display_name = meta
                    .get("display_name")
                    .and_then(serde_json::Value::as_str)
                    .map(ToOwned::to_owned);
                let mastery_rank = meta
                    .get("mastery_rank")
                    .and_then(serde_json::Value::as_i64)
                    .map(|v| v as i32);
                Ok(PersonalProfileSummary {
                    account_id,
                    display_name,
                    mastery_rank,
                    star_chart,
                    intrinsics,
                    codex_scans,
                    synced_at_ms,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    // ---- Baro Ki'Teer Visits (survives cache.db wipes!) ----

    pub fn upsert_baro_visits(&self, visits: &[BaroVisit]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        for visit in visits {
            tx.execute(
                "INSERT INTO baro_visits (visit_id, arrived_at_ms, departed_at_ms, relay_location, source)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(visit_id) DO UPDATE SET
                   arrived_at_ms = excluded.arrived_at_ms,
                   departed_at_ms = COALESCE(excluded.departed_at_ms, baro_visits.departed_at_ms),
                   relay_location = COALESCE(excluded.relay_location, baro_visits.relay_location),
                   source = excluded.source",
                params![
                    visit.visit_id,
                    visit.arrived_at_ms,
                    visit.departed_at_ms,
                    visit.relay_location,
                    visit.source
                ],
            )?;
            for item in &visit.items {
                tx.execute(
                    "INSERT INTO baro_visit_items (visit_id, internal_path, item_name, ducats, credits)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(visit_id, internal_path) DO UPDATE SET
                       item_name = excluded.item_name,
                       ducats = COALESCE(excluded.ducats, baro_visit_items.ducats),
                       credits = COALESCE(excluded.credits, baro_visit_items.credits)",
                    params![
                        visit.visit_id,
                        item.internal_path.as_str(),
                        item.item_name,
                        item.ducats,
                        item.credits
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_baro_visits(&self) -> Result<Vec<BaroVisit>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT visit_id, arrived_at_ms, departed_at_ms, relay_location, source
             FROM baro_visits ORDER BY arrived_at_ms DESC",
        )?;
        let mut visits: Vec<BaroVisit> = stmt
            .query_map([], |r| {
                Ok(BaroVisit {
                    visit_id: r.get(0)?,
                    arrived_at_ms: r.get(1)?,
                    departed_at_ms: r.get(2)?,
                    relay_location: r.get(3)?,
                    source: r.get(4)?,
                    items: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut item_stmt = conn.prepare(
            "SELECT internal_path, item_name, ducats, credits FROM baro_visit_items WHERE visit_id = ?1",
        )?;
        for visit in &mut visits {
            visit.items = item_stmt
                .query_map(params![&visit.visit_id], |r| {
                    let p: String = r.get(0)?;
                    Ok(BaroVisitItem {
                        internal_path: InternalPath::normalize_lossy(&p),
                        item_name: r.get(1)?,
                        ducats: r.get(2)?,
                        credits: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(visits)
    }

    // ---- Long-term Price History (>90d survival) ----

    pub fn upsert_price_history_days(&self, days: &[PriceHistoryDay]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO wfm_price_history_daily
                 (market_slug, mod_rank, subtype, day_utc, volume, min_price, max_price, open_price, closed_price, avg_price, wa_price, median, donch_top, donch_bot)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(market_slug, mod_rank, subtype, day_utc) DO UPDATE SET
                   volume = excluded.volume,
                   min_price = excluded.min_price,
                   max_price = excluded.max_price,
                   open_price = excluded.open_price,
                   closed_price = excluded.closed_price,
                   avg_price = excluded.avg_price,
                   wa_price = excluded.wa_price,
                   median = excluded.median,
                   donch_top = excluded.donch_top,
                   donch_bot = excluded.donch_bot",
            )?;
            for d in days {
                stmt.execute(params![
                    d.variant.market_slug.as_str(),
                    d.variant.mod_rank,
                    d.variant.subtype,
                    d.day_utc,
                    d.volume,
                    d.min_price,
                    d.max_price,
                    d.open_price,
                    d.closed_price,
                    d.avg_price,
                    d.wa_price,
                    d.median,
                    d.donch_top,
                    d.donch_bot
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_price_history(
        &self,
        variant: &MarketVariant,
    ) -> Result<Vec<PriceHistoryDay>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT day_utc, volume, min_price, max_price, open_price, closed_price, avg_price, wa_price, median, donch_top, donch_bot
             FROM wfm_price_history_daily
             WHERE market_slug = ?1 AND mod_rank = ?2 AND subtype = ?3
             ORDER BY day_utc ASC",
        )?;
        let rows = stmt.query_map(
            params![
                variant.market_slug.as_str(),
                variant.mod_rank,
                variant.subtype
            ],
            |r| {
                Ok(PriceHistoryDay {
                    variant: variant.clone(),
                    day_utc: r.get(0)?,
                    volume: r.get(1)?,
                    min_price: r.get(2)?,
                    max_price: r.get(3)?,
                    open_price: r.get(4)?,
                    closed_price: r.get(5)?,
                    avg_price: r.get(6)?,
                    wa_price: r.get(7)?,
                    median: r.get(8)?,
                    donch_top: r.get(9)?,
                    donch_bot: r.get(10)?,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Trade Ledger, Import Batches & Rollback ----

    pub fn insert_import_batch(&self, batch: &ImportBatch) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO import_batches (id, kind, source_filename, imported_at_ms, inserted_count, skipped_count, rolled_back_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                batch.id,
                batch.kind,
                batch.source_filename,
                batch.imported_at_ms,
                batch.inserted_count,
                batch.skipped_count,
                batch.rolled_back_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn insert_trade(&self, trade: &TradeRecord) -> Result<bool, StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO trades
             (id, occurred_at_ms, trade_type, partner_name, plat_gained, plat_spent, credits_tax, source, source_record_id, import_batch_id, log_stamp, notes, edited_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                trade.id,
                trade.occurred_at_ms,
                trade.trade_type,
                trade.partner_name,
                trade.plat_gained,
                trade.plat_spent,
                trade.credits_tax,
                trade.source,
                trade.source_record_id,
                trade.import_batch_id,
                trade.log_stamp,
                trade.notes,
                trade.edited_at_ms
            ],
        )?;
        if inserted > 0 {
            let mut stmt = tx.prepare(
                "INSERT INTO trade_items (trade_id, direction, internal_path, market_slug, item_name, quantity, mod_rank, subtype)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for item in &trade.items {
                let dir = match item.direction {
                    TradeDirection::Given => "given",
                    TradeDirection::Received => "received",
                };
                stmt.execute(params![
                    trade.id,
                    dir,
                    item.internal_path.as_ref().map(InternalPath::as_str),
                    item.market_slug.as_ref().map(MarketSlug::as_str),
                    item.item_name,
                    item.quantity,
                    item.mod_rank,
                    item.subtype
                ])?;
            }
        }
        tx.commit()?;
        Ok(inserted > 0)
    }

    pub fn load_trades(&self) -> Result<Vec<TradeRecord>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, occurred_at_ms, trade_type, partner_name, plat_gained, plat_spent, credits_tax, source, source_record_id, import_batch_id, log_stamp, notes, edited_at_ms
             FROM trades ORDER BY occurred_at_ms DESC",
        )?;
        let mut trades: Vec<TradeRecord> = stmt
            .query_map([], |r| {
                Ok(TradeRecord {
                    id: r.get(0)?,
                    occurred_at_ms: r.get(1)?,
                    trade_type: r.get(2)?,
                    partner_name: r.get(3)?,
                    plat_gained: r.get(4)?,
                    plat_spent: r.get(5)?,
                    credits_tax: r.get(6)?,
                    source: r.get(7)?,
                    source_record_id: r.get(8)?,
                    import_batch_id: r.get(9)?,
                    log_stamp: r.get(10)?,
                    notes: r.get(11)?,
                    edited_at_ms: r.get(12)?,
                    items: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut item_stmt = conn.prepare(
            "SELECT direction, internal_path, market_slug, item_name, quantity, mod_rank, subtype
             FROM trade_items WHERE trade_id = ?1 ORDER BY id ASC",
        )?;
        for t in &mut trades {
            t.items = item_stmt
                .query_map(params![&t.id], |r| {
                    let dir_s: String = r.get(0)?;
                    let direction = if dir_s == "given" {
                        TradeDirection::Given
                    } else {
                        TradeDirection::Received
                    };
                    let ip: Option<String> = r.get(1)?;
                    let slug: Option<String> = r.get(2)?;
                    Ok(TradeItemLine {
                        direction,
                        internal_path: ip.map(|s| InternalPath::normalize_lossy(&s)),
                        market_slug: slug.and_then(|s| MarketSlug::new(&s).ok()),
                        item_name: r.get(3)?,
                        quantity: r.get(4)?,
                        mod_rank: r.get(5)?,
                        subtype: r.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(trades)
    }

    pub fn update_trade_notes_and_edit_stamp(
        &self,
        trade_id: &str,
        notes: Option<&str>,
        edited_at_ms: i64,
    ) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE trades SET notes = ?1, edited_at_ms = ?2 WHERE id = ?3",
            params![notes, edited_at_ms, trade_id],
        )?;
        Ok(())
    }

    /// Roll back an `ImportBatch`, deleting ONLY unmodified trades (`edited_at_ms IS NULL`)
    /// and returning `(deleted_trades, preserved_edited_trades)`.
    pub fn rollback_import_batch(
        &self,
        batch_id: &str,
        rolled_back_at_ms: i64,
    ) -> Result<(usize, usize), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let preserved_i64: i64 = tx.query_row(
            "SELECT COUNT(*) FROM trades WHERE import_batch_id = ?1 AND edited_at_ms IS NOT NULL",
            params![batch_id],
            |r| r.get(0),
        )?;
        let preserved = usize::try_from(preserved_i64).unwrap_or(0);
        let deleted = tx.execute(
            "DELETE FROM trades WHERE import_batch_id = ?1 AND edited_at_ms IS NULL",
            params![batch_id],
        )?;
        tx.execute(
            "DELETE FROM daily_wealth_snapshots WHERE import_batch_id = ?1",
            params![batch_id],
        )?;
        tx.execute(
            "UPDATE import_batches SET rolled_back_at_ms = ?1 WHERE id = ?2",
            params![rolled_back_at_ms, batch_id],
        )?;
        tx.commit()?;
        Ok((deleted, preserved))
    }

    pub fn record_trade_order_match(&self, m: &TradeOrderMatch) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO trade_order_matches (trade_id, match_stage, wfm_order_id, wfm_contract_id, matched_slug, closed_qty, status, matched_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                m.trade_id,
                m.match_stage,
                m.wfm_order_id,
                m.wfm_contract_id,
                m.matched_slug.as_ref().map(MarketSlug::as_str),
                m.closed_qty,
                m.status,
                m.matched_at_ms
            ],
        )?;
        Ok(())
    }

    // ---- Daily Wealth Snapshots ----

    pub fn upsert_daily_wealth(
        &self,
        snap: &DailyWealthSnapshot,
        overwrite_existing: bool,
    ) -> Result<bool, StorageError> {
        let conn = self.lock_conn()?;
        let sql = if overwrite_existing {
            "INSERT INTO daily_wealth_snapshots
             (day_local, captured_at_ms, platinum, credits, endo, ducats, aya, vitus, inventory_value_plat, mastery_xp, relics_opened, trades_count, extra_resources_json, import_batch_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             ON CONFLICT(day_local) DO UPDATE SET
               captured_at_ms = excluded.captured_at_ms,
               platinum = COALESCE(excluded.platinum, daily_wealth_snapshots.platinum),
               credits = COALESCE(excluded.credits, daily_wealth_snapshots.credits),
               endo = COALESCE(excluded.endo, daily_wealth_snapshots.endo),
               ducats = COALESCE(excluded.ducats, daily_wealth_snapshots.ducats),
               aya = COALESCE(excluded.aya, daily_wealth_snapshots.aya),
               vitus = COALESCE(excluded.vitus, daily_wealth_snapshots.vitus),
               inventory_value_plat = COALESCE(excluded.inventory_value_plat, daily_wealth_snapshots.inventory_value_plat),
               mastery_xp = COALESCE(excluded.mastery_xp, daily_wealth_snapshots.mastery_xp),
               relics_opened = COALESCE(excluded.relics_opened, daily_wealth_snapshots.relics_opened),
               trades_count = COALESCE(excluded.trades_count, daily_wealth_snapshots.trades_count),
               extra_resources_json = COALESCE(excluded.extra_resources_json, daily_wealth_snapshots.extra_resources_json)"
        } else {
            "INSERT OR IGNORE INTO daily_wealth_snapshots
             (day_local, captured_at_ms, platinum, credits, endo, ducats, aya, vitus, inventory_value_plat, mastery_xp, relics_opened, trades_count, extra_resources_json, import_batch_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"
        };
        let n = conn.execute(
            sql,
            params![
                snap.day_local,
                snap.captured_at_ms,
                snap.platinum,
                snap.credits,
                snap.endo,
                snap.ducats,
                snap.aya,
                snap.vitus,
                snap.inventory_value_plat,
                snap.mastery_xp,
                snap.relics_opened,
                snap.trades_count,
                snap.extra_resources_json,
                snap.import_batch_id
            ],
        )?;
        Ok(n > 0)
    }

    pub fn load_daily_wealth(&self) -> Result<Vec<DailyWealthSnapshot>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT day_local, captured_at_ms, platinum, credits, endo, ducats, aya, vitus, inventory_value_plat, mastery_xp, relics_opened, trades_count, extra_resources_json, import_batch_id
             FROM daily_wealth_snapshots ORDER BY day_local ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(DailyWealthSnapshot {
                day_local: r.get(0)?,
                captured_at_ms: r.get(1)?,
                platinum: r.get(2)?,
                credits: r.get(3)?,
                endo: r.get(4)?,
                ducats: r.get(5)?,
                aya: r.get(6)?,
                vitus: r.get(7)?,
                inventory_value_plat: r.get(8)?,
                mastery_xp: r.get(9)?,
                relics_opened: r.get(10)?,
                trades_count: r.get(11)?,
                extra_resources_json: r.get(12)?,
                import_batch_id: r.get(13)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Mission, Arbi & PT Runs ----

    pub fn insert_mission_run(&self, run: &MissionRun) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        write_mission_run_in_tx(&tx, run)?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_mission_runs(&self) -> Result<Vec<MissionRun>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, ended_at_ms, mission_type, location, end_reason, credits_gained, endo_gained, est_plat, est_ducats, sync_oid, is_approximate
             FROM mission_runs ORDER BY ended_at_ms DESC",
        )?;
        let mut runs: Vec<MissionRun> = stmt
            .query_map([], |r| {
                Ok(MissionRun {
                    id: r.get(0)?,
                    ended_at_ms: r.get(1)?,
                    mission_type: r.get(2)?,
                    location: r.get(3)?,
                    end_reason: r.get(4)?,
                    credits_gained: r.get(5)?,
                    endo_gained: r.get(6)?,
                    est_plat: r.get(7)?,
                    est_ducats: r.get(8)?,
                    sync_oid: r.get(9)?,
                    is_approximate: r.get::<_, i32>(10)? != 0,
                    items: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut item_stmt = conn.prepare(
            "SELECT internal_path, item_name, quantity, est_plat_unit, est_ducats_unit FROM mission_run_items WHERE run_id = ?1",
        )?;
        for run in &mut runs {
            run.items = item_stmt
                .query_map(params![&run.id], |r| {
                    let p: String = r.get(0)?;
                    Ok(MissionRunItem {
                        internal_path: InternalPath::normalize_lossy(&p),
                        item_name: r.get(1)?,
                        quantity: r.get(2)?,
                        est_plat_unit: r.get(3)?,
                        est_ducats_unit: r.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(runs)
    }

    // ---- User Pins (Foundry, Mastery, Dailies, Syndicates, Saved Selections, etc.) ----

    pub fn upsert_pin(
        &self,
        kind: &str,
        target_key: &str,
        payload_json: Option<&str>,
        created_at_ms: i64,
    ) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO user_pins (kind, target_key, payload_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(kind, target_key) DO UPDATE SET
               payload_json = excluded.payload_json,
               created_at_ms = excluded.created_at_ms",
            params![kind, target_key, payload_json, created_at_ms],
        )?;
        Ok(())
    }

    pub fn delete_pin(&self, kind: &str, target_key: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM user_pins WHERE kind = ?1 AND target_key = ?2",
            params![kind, target_key],
        )?;
        Ok(())
    }

    pub fn list_pins(
        &self,
        kind: &str,
    ) -> Result<Vec<(String, Option<String>, i64)>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT target_key, payload_json, created_at_ms FROM user_pins WHERE kind = ?1 ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Market Alerts & Notification History ----

    pub fn upsert_market_alert_rule(&self, rule: &MarketAlertRule) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO market_alert_rules (id, kind, enabled, config_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                rule.id,
                rule.kind,
                i32::from(rule.enabled),
                serde_json::to_string(&rule.config)?,
                rule.created_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn list_market_alert_rules(&self) -> Result<Vec<MarketAlertRule>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, enabled, config_json, created_at_ms FROM market_alert_rules ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let cfg: String = r.get(3)?;
            Ok(MarketAlertRule {
                id: r.get(0)?,
                kind: r.get(1)?,
                enabled: r.get::<_, i32>(2)? != 0,
                config: serde_json::from_str(&cfg).unwrap_or(serde_json::Value::Null),
                created_at_ms: r.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn record_market_alert_hit(&self, hit: &MarketAlertHit) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO market_alert_hits (rule_id, triggered_at_ms, summary, payload_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                hit.rule_id,
                hit.triggered_at_ms,
                hit.summary,
                serde_json::to_string(&hit.payload)?
            ],
        )?;
        Ok(())
    }

    /// Append to `notification_log`, enforcing the rolling 500-entry cap.
    pub fn append_notification(
        &self,
        kind: &str,
        source: &str,
        title: &str,
        body: Option<&str>,
        payload: &serde_json::Value,
        created_at_ms: i64,
    ) -> Result<i64, StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO notification_log (kind, source, title, body, payload_json, created_at_ms, read)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![
                kind,
                source,
                title,
                body,
                serde_json::to_string(payload)?,
                created_at_ms
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM notification_log WHERE id NOT IN (SELECT id FROM notification_log ORDER BY id DESC LIMIT 500)",
            [],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn mark_all_notifications_read(&self) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute("UPDATE notification_log SET read = 1 WHERE read = 0", [])?;
        Ok(())
    }

    pub fn list_notifications(&self) -> Result<Vec<NotificationLogEntry>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, source, title, body, payload_json, created_at_ms, read
             FROM notification_log ORDER BY id DESC LIMIT 500",
        )?;
        let rows = stmt.query_map([], |r| {
            let payload_raw: Option<String> = r.get(5)?;
            Ok(NotificationLogEntry {
                id: r.get(0)?,
                kind: r.get(1)?,
                source: r.get(2)?,
                title: r.get(3)?,
                body: r.get(4)?,
                payload: payload_raw
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null),
                created_at_ms: r.get(6)?,
                read: r.get::<_, i32>(7)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Bulk Sell Crash-Recovery Journal ----

    pub fn create_bulk_sell_batch(
        &self,
        batch_id: &str,
        created_at_ms: i64,
        intents: &[BulkSellIntent],
    ) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO bulk_sell_batches (id, created_at_ms, status, summary_json) VALUES (?1, ?2, 'pending', NULL)",
            params![batch_id, created_at_ms],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO bulk_sell_intents
                 (id, batch_id, market_slug, wfm_item_id, mod_rank, subtype, action, existing_order_id, target_platinum, target_quantity, per_trade, visible, state, wfm_order_id, error_text, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?;
            for intent in intents {
                stmt.execute(params![
                    intent.id,
                    batch_id,
                    intent.variant.market_slug.as_str(),
                    intent.wfm_item_id,
                    intent.variant.mod_rank,
                    intent.variant.subtype,
                    intent.action,
                    intent.existing_order_id,
                    intent.target_platinum,
                    intent.target_quantity,
                    intent.per_trade,
                    i32::from(intent.visible),
                    intent.state.as_str(),
                    intent.wfm_order_id,
                    intent.error_text,
                    intent.updated_at_ms
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_bulk_sell_intent_state(
        &self,
        intent_id: &str,
        state: OrderIntentState,
        wfm_order_id: Option<&str>,
        error_text: Option<&str>,
        updated_at_ms: i64,
    ) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE bulk_sell_intents
             SET state = ?1, wfm_order_id = COALESCE(?2, wfm_order_id), error_text = ?3, updated_at_ms = ?4
             WHERE id = ?5",
            params![state.as_str(), wfm_order_id, error_text, updated_at_ms, intent_id],
        )?;
        Ok(())
    }

    pub fn load_incomplete_bulk_sell_intents(&self) -> Result<Vec<BulkSellIntent>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, batch_id, market_slug, wfm_item_id, mod_rank, subtype, action, existing_order_id, target_platinum, target_quantity, per_trade, visible, state, wfm_order_id, error_text, updated_at_ms
             FROM bulk_sell_intents WHERE state IN ('pending', 'in_flight') ORDER BY updated_at_ms ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let slug_s: String = r.get(2)?;
            let state_s: String = r.get(12)?;
            Ok(BulkSellIntent {
                id: r.get(0)?,
                batch_id: r.get(1)?,
                variant: MarketVariant {
                    market_slug: MarketSlug::new(&slug_s)
                        .unwrap_or_else(|_| MarketSlug::new("unknown").expect("literal valid")),
                    mod_rank: r.get(4)?,
                    subtype: r.get(5)?,
                },
                wfm_item_id: r.get(3)?,
                action: r.get(6)?,
                existing_order_id: r.get(7)?,
                target_platinum: r.get(8)?,
                target_quantity: r.get(9)?,
                per_trade: r.get(10)?,
                visible: r.get::<_, i32>(11)? != 0,
                state: OrderIntentState::parse_str(&state_s).unwrap_or(OrderIntentState::Pending),
                wfm_order_id: r.get(13)?,
                error_text: r.get(14)?,
                updated_at_ms: r.get(15)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}

fn apply_user_pragmas(conn: &Connection, is_file: bool) -> Result<(), StorageError> {
    if is_file {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn run_migrations(conn: &Connection, db_path: Option<&Path>) -> Result<(), StorageError> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > CURRENT_USER_SCHEMA_VERSION {
        return Err(StorageError::Schema(format!(
            "user.db schema version v{current} is newer than supported v{CURRENT_USER_SCHEMA_VERSION}"
        )));
    }

    let pending: Vec<&UserMigration> = USER_MIGRATIONS
        .iter()
        .filter(|m| m.version > current)
        .collect();
    if pending.is_empty() {
        return Ok(());
    }

    // Write pre-migration backup (`user.db.bak-v<old>`) whenever upgrading an existing file-backed DB.
    if current > 0
        && let Some(path) = db_path
        && path.exists()
    {
        let backup_name = format!(
            "{}.bak-v{current}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        let backup_path = path.with_file_name(backup_name);
        let mut dst = Connection::open(&backup_path)?;
        let backup = Backup::new(conn, &mut dst)?;
        backup.run_to_completion(64, Duration::from_millis(5), None)?;
    }

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));

    for migration in pending {
        let hash = hex::encode(Sha256::digest(migration.sql.as_bytes()));
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let apply = (|| -> Result<(), StorageError> {
            conn.execute_batch(migration.sql)?;
            conn.execute(
                "INSERT OR REPLACE INTO _schema_migrations (version, applied_at_ms, sha256) VALUES (?1, ?2, ?3)",
                params![migration.version, now_ms, hash],
            )?;
            conn.pragma_update(None, "user_version", migration.version)?;
            Ok(())
        })();
        match apply {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }

    Ok(())
}

fn write_normalized_inventory_in_tx(
    tx: &rusqlite::Transaction<'_>,
    inv: &NormalizedInventory,
) -> Result<(), StorageError> {
    tx.execute_batch(
        "DELETE FROM inventory_holdings;
         DELETE FROM inventory_rivens;
         DELETE FROM inventory_pending_recipes;
         DELETE FROM inventory_syndicates;
         DELETE FROM inventory_mastery_xp;",
    )?;

    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO inventory_holdings
             (internal_path, item_oid, category, mod_rank, subtype, quantity, xp, forma_count, polarized, equipped, extra_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for h in &inv.holdings {
            let extra = if h.extra.is_null() {
                None
            } else {
                Some(serde_json::to_string(&h.extra)?)
            };
            stmt.execute(params![
                h.internal_path.as_str(),
                h.item_oid,
                h.category,
                h.mod_rank,
                h.subtype,
                h.quantity,
                h.xp,
                h.forma_count,
                h.polarized,
                i32::from(h.equipped),
                extra
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO inventory_rivens
             (item_oid, internal_path, compat_path, weapon_slug, polarity, mastery_req, rerolls, mod_rank, is_veiled, challenge_json, fingerprint_raw, buffs_json, curse_json, seed_u64_text, extra_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )?;
        for r in &inv.rivens {
            let extra = if r.extra.is_null() {
                None
            } else {
                Some(serde_json::to_string(&r.extra)?)
            };
            stmt.execute(params![
                r.item_oid,
                r.internal_path.as_str(),
                r.compat_path.as_ref().map(InternalPath::as_str),
                r.weapon_slug,
                r.polarity,
                r.mastery_req,
                r.rerolls,
                r.mod_rank,
                i32::from(r.is_veiled),
                r.challenge_json,
                r.fingerprint_raw,
                r.buffs_json,
                r.curse_json,
                r.seed_u64_text,
                extra
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO inventory_pending_recipes (item_oid, internal_path, completion_at_ms)
             VALUES (?1, ?2, ?3)",
        )?;
        for p in &inv.pending_recipes {
            stmt.execute(params![
                p.item_oid,
                p.internal_path.as_str(),
                p.completion_at_ms
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO inventory_syndicates (syndicate_tag, standing, title_rank, daily_cap_remaining)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for s in &inv.syndicates {
            stmt.execute(params![
                s.syndicate_tag,
                s.standing,
                s.title_rank,
                s.daily_cap_remaining
            ])?;
        }
    }

    {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO inventory_mastery_xp (internal_path, xp, mastered, helminth_subsumed, gilded)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for m in &inv.mastery_xp {
            stmt.execute(params![
                m.internal_path.as_str(),
                m.xp,
                i32::from(m.mastered),
                i32::from(m.helminth_subsumed),
                i32::from(m.gilded)
            ])?;
        }
    }

    tx.execute(
        "INSERT INTO inventory_currencies (id, platinum, regular_credits, endo, ducats, aya, vitus_essence, updated_at_ms)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
           platinum = excluded.platinum,
           regular_credits = excluded.regular_credits,
           endo = excluded.endo,
           ducats = excluded.ducats,
           aya = excluded.aya,
           vitus_essence = excluded.vitus_essence,
           updated_at_ms = excluded.updated_at_ms",
        params![
            inv.currencies.platinum,
            inv.currencies.regular_credits,
            inv.currencies.endo,
            inv.currencies.ducats,
            inv.currencies.aya,
            inv.currencies.vitus_essence,
            inv.currencies.updated_at_ms
        ],
    )?;
    Ok(())
}

fn write_mission_run_in_tx(
    tx: &rusqlite::Transaction<'_>,
    run: &MissionRun,
) -> Result<(), StorageError> {
    tx.execute(
        "INSERT OR REPLACE INTO mission_runs
         (id, ended_at_ms, mission_type, location, end_reason, credits_gained, endo_gained, est_plat, est_ducats, sync_oid, is_approximate)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            run.id,
            run.ended_at_ms,
            run.mission_type,
            run.location,
            run.end_reason,
            run.credits_gained,
            run.endo_gained,
            run.est_plat,
            run.est_ducats,
            run.sync_oid,
            i32::from(run.is_approximate)
        ],
    )?;
    for item in &run.items {
        tx.execute(
            "INSERT OR REPLACE INTO mission_run_items (run_id, internal_path, item_name, quantity, est_plat_unit, est_ducats_unit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                run.id,
                item.internal_path.as_str(),
                item.item_name,
                item.quantity,
                item.est_plat_unit,
                item.est_ducats_unit
            ],
        )?;
    }
    Ok(())
}
