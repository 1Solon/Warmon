//! Verified `.zip` `User Backup` & Restore (`M6.2`–`M6.3`, `08-imports-backups-and-privacy.md`):
//! - Uses SQLite Online Backup API (`UserDb::backup_to`) so live WAL writers never corrupt backups
//! - Packages `user.db`, TOML configs (`config.toml`, `overlay.toml`, `workspaces.toml`), and `manifest.json`
//! - Verified restore rejects zip-slip (`..`, absolute paths), rejects Unix symlinks, verifies
//!   `PRAGMA quick_check` + `user_version <= CURRENT_SCHEMA_VERSION`, and preserves `user.db.bak-pre-restore`.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{CURRENT_USER_SCHEMA_VERSION, DataPaths, StorageError, UserDb};

const MAX_BACKUP_MEMBER_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBackupManifest {
    pub format_version: u32,
    pub user_schema_version: u32,
    pub created_at_ms: i64,
    pub files: Vec<String>,
}

/// Create a verified `.zip` `User Backup` using SQLite's Online Backup API + TOML configs.
pub fn create_user_backup_zip(
    user_db: &UserDb,
    paths: &DataPaths,
    dest_zip: &Path,
    created_at_ms: i64,
) -> Result<UserBackupManifest, StorageError> {
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }
    let stage_db = paths.root().join(".user-backup-stage.db");
    user_db.backup_to(&stage_db)?;
    let schema_ver = UserDb::verify_candidate_file(&stage_db)?;

    let out_file = File::create(dest_zip)?;
    let mut writer = ZipWriter::new(out_file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let mut archived_files = Vec::new();
    // 1. Add verified `user.db`.
    writer
        .start_file("user.db", opts)
        .map_err(|e| StorageError::Schema(format!("zip write user.db: {e}")))?;
    let db_bytes = fs::read(&stage_db)?;
    writer.write_all(&db_bytes)?;
    let _ = fs::remove_file(&stage_db);
    archived_files.push("user.db".to_owned());

    // 2. Add present TOML configuration files.
    for (name, path) in [
        ("config.toml", paths.config_toml()),
        ("overlay.toml", paths.overlay_toml()),
        ("workspaces.toml", paths.workspaces_toml()),
    ] {
        if path.exists() {
            writer
                .start_file(name, opts)
                .map_err(|e| StorageError::Schema(format!("zip write {name}: {e}")))?;
            writer.write_all(&fs::read(&path)?)?;
            archived_files.push(name.to_owned());
        }
    }

    let manifest = UserBackupManifest {
        format_version: 1,
        user_schema_version: schema_ver,
        created_at_ms,
        files: archived_files,
    };
    writer
        .start_file("manifest.json", opts)
        .map_err(|e| StorageError::Schema(format!("zip write manifest.json: {e}")))?;
    writer.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;
    writer
        .finish()
        .map_err(|e| StorageError::Schema(format!("zip finish: {e}")))?;

    Ok(manifest)
}

/// Verify and restore a `.zip` `User Backup` into `paths`, rejecting zip-slip, symlinks,
/// corrupt SQLite files, and future schema versions, holding an exclusive profile maintenance
/// lock throughout, preserving `user.db.bak-pre-restore`, and rolling back every target file
/// if any step fails.
pub fn restore_user_backup_zip(
    zip_path: &Path,
    paths: &DataPaths,
) -> Result<UserBackupManifest, StorageError> {
    restore_user_backup_zip_inner(zip_path, paths, None, None)
}

#[cfg(test)]
pub(crate) fn restore_user_backup_zip_with_fault(
    zip_path: &Path,
    paths: &DataPaths,
    fail_on_file: Option<&str>,
) -> Result<UserBackupManifest, StorageError> {
    restore_user_backup_zip_inner(zip_path, paths, fail_on_file, None)
}

#[cfg(test)]
pub(crate) fn restore_user_backup_zip_with_hook(
    zip_path: &Path,
    paths: &DataPaths,
    fail_on_file: Option<&str>,
    on_before_replace: Option<&dyn Fn(&DataPaths)>,
) -> Result<UserBackupManifest, StorageError> {
    restore_user_backup_zip_inner(zip_path, paths, fail_on_file, on_before_replace)
}

const RECOVERY_MARKER_FILE: &str = ".recovery-preserved";

fn find_unresolved_recovery_dir(root: &Path) -> io::Result<Option<std::path::PathBuf>> {
    if !root.exists() {
        return Ok(None);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        if name_str.starts_with(".restore-recovery-")
            || (name_str.starts_with(".restore-stage-")
                && (path.join(RECOVERY_MARKER_FILE).exists() || path.join("rollback").exists()))
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn unique_restore_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

fn restore_user_backup_zip_inner(
    zip_path: &Path,
    paths: &DataPaths,
    fail_on_file: Option<&str>,
    on_before_replace: Option<&dyn Fn(&DataPaths)>,
) -> Result<UserBackupManifest, StorageError> {
    // Hold an exclusive OS profile lock honored by `UserDb::open` for the ENTIRE restore
    // lifecycle (snapshot, config backups, sidecar cleanup, replacement, and rollback).
    let _profile_lock = crate::user_db::acquire_profile_exclusive_lock(paths.root())?;

    // Refuse to start a new restore if an earlier failed rollback left unresolved recovery files,
    // so retrying restore can never destroy recovery copies or overwrite `user.db.bak-pre-restore`.
    if let Some(existing_recovery) = find_unresolved_recovery_dir(paths.root())? {
        return Err(StorageError::Schema(format!(
            "unresolved restore recovery directory exists at {}; inspect or move it before retrying restore",
            existing_recovery.display()
        )));
    }

    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| StorageError::Schema(format!("invalid backup zip: {e}")))?;

    let suffix = unique_restore_suffix();
    let stage_dir = paths.root().join(format!(".restore-stage-{suffix}"));
    fs::create_dir_all(&stage_dir)?;

    let mut preserve_stage_for_recovery = false;
    let res = (|| -> Result<UserBackupManifest, StorageError> {
        let mut has_user_db = false;
        let mut manifest: Option<UserBackupManifest> = None;

        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| StorageError::Schema(format!("zip entry {i}: {e}")))?;
            let name = entry
                .name()
                .map_err(|e| StorageError::Schema(format!("zip entry name {i}: {e}")))?
                .into_owned();

            // Reject zip-slip (`..`, leading `/`, backslashes, drive prefixes).
            if name.starts_with('/')
                || name.starts_with('\\')
                || name.contains("..")
                || name.contains(':')
            {
                return Err(StorageError::Schema(format!(
                    "zip-slip path rejected in backup: {name}"
                )));
            }
            // Reject Unix symlinks (`S_IFLNK = 0o120000`).
            if let Some(mode) = entry.unix_mode()
                && (mode & 0o170_000) == 0o120_000
            {
                return Err(StorageError::Schema(format!(
                    "symlink rejected in backup: {name}"
                )));
            }
            let allowed = matches!(
                name.as_str(),
                "user.db" | "config.toml" | "overlay.toml" | "workspaces.toml" | "manifest.json"
            );
            if !allowed {
                continue;
            }
            let mut buf = Vec::new();
            let mut limited = entry.take(MAX_BACKUP_MEMBER_BYTES + 1);
            limited.read_to_end(&mut buf)?;
            if (buf.len() as u64) > MAX_BACKUP_MEMBER_BYTES {
                return Err(StorageError::Schema(format!(
                    "backup member {name} exceeds size limit"
                )));
            }
            if name == "manifest.json" {
                manifest = Some(serde_json::from_slice(&buf)?);
            } else {
                fs::write(stage_dir.join(&name), &buf)?;
                if name == "user.db" {
                    has_user_db = true;
                }
            }
        }

        if !has_user_db {
            return Err(StorageError::Schema("backup zip missing user.db".into()));
        }

        if let Some(ref mf) = manifest {
            if mf.format_version != 1 {
                return Err(StorageError::Schema(format!(
                    "unsupported backup format version {}",
                    mf.format_version
                )));
            }
            if mf.user_schema_version > CURRENT_USER_SCHEMA_VERSION {
                return Err(StorageError::Schema(format!(
                    "backup manifest schema version {} is newer than supported {CURRENT_USER_SCHEMA_VERSION}",
                    mf.user_schema_version
                )));
            }
        }

        let staged_db = stage_dir.join("user.db");
        let ver = UserDb::verify_candidate_file(&staged_db)?;
        if ver > CURRENT_USER_SCHEMA_VERSION {
            return Err(StorageError::Schema(format!(
                "backup schema version {ver} is newer than supported {CURRENT_USER_SCHEMA_VERSION}"
            )));
        }

        // Back up EVERY destination before mutating anything so mid-restore failures roll back cleanly.
        let rollback_dir = stage_dir.join("rollback");
        fs::create_dir_all(&rollback_dir)?;

        let live_db = paths.user_db();
        let pre_restore = live_db.with_file_name("user.db.bak-pre-restore");
        let db_existed = live_db.exists();
        if db_existed {
            snapshot_sqlite_while_exclusive(&live_db, &pre_restore)?;
        }

        let config_targets = [
            ("config.toml", paths.config_toml()),
            ("overlay.toml", paths.overlay_toml()),
            ("workspaces.toml", paths.workspaces_toml()),
        ];
        let mut rollback_entries: Vec<(std::path::PathBuf, Option<std::path::PathBuf>)> =
            Vec::new();
        rollback_entries.push((live_db.clone(), db_existed.then(|| pre_restore.clone())));
        for (name, dest) in &config_targets {
            if stage_dir.join(name).exists() {
                if dest.exists() {
                    let bak = rollback_dir.join(name);
                    fs::copy(dest, &bak)?;
                    rollback_entries.push((dest.clone(), Some(bak)));
                } else {
                    rollback_entries.push((dest.clone(), None));
                }
            }
        }

        let rollback_all =
            |entries: &[(std::path::PathBuf, Option<std::path::PathBuf>)]| -> Vec<String> {
                let mut errs = Vec::new();
                if let Err(err) = remove_sqlite_sidecars(&live_db) {
                    errs.push(format!("remove sidecars during rollback: {err}"));
                }
                for (dest, bak) in entries {
                    if let Some(bak_path) = bak {
                        if let Err(err) = atomic_replace_file(bak_path, dest) {
                            errs.push(format!(
                                "restore {} from {}: {err}",
                                dest.display(),
                                bak_path.display()
                            ));
                        }
                    } else if dest.exists()
                        && let Err(err) = fs::remove_file(dest)
                    {
                        errs.push(format!("remove newly created {}: {err}", dest.display()));
                    }
                }
                errs
            };

        let mut fail_with_rollback = |orig_err: StorageError| -> StorageError {
            let mut rb_errs = rollback_all(&rollback_entries);
            if rb_errs.is_empty() {
                orig_err
            } else {
                preserve_stage_for_recovery = true;
                // Write a durable recovery marker BEFORE renaming so even a rename failure still
                // causes subsequent restore attempts to detect and preserve recovery material.
                if let Err(err) = fs::write(
                    stage_dir.join(RECOVERY_MARKER_FILE),
                    b"unresolved rollback recovery",
                ) {
                    rb_errs.push(format!("write recovery marker: {err}"));
                }
                let recovery_dir = paths.root().join(format!(".restore-recovery-{suffix}"));
                let preserved_path = match fs::rename(&stage_dir, &recovery_dir) {
                    Ok(()) => recovery_dir,
                    Err(err) => {
                        rb_errs.push(format!(
                            "rename recovery dir to {}: {err}",
                            recovery_dir.display()
                        ));
                        stage_dir.clone()
                    }
                };
                if pre_restore.exists()
                    && let Err(err) =
                        fs::copy(&pre_restore, preserved_path.join("user.db.bak-pre-restore"))
                {
                    rb_errs.push(format!(
                        "copy pre-restore db into {}: {err}",
                        preserved_path.display()
                    ));
                }
                StorageError::Schema(format!(
                    "{orig_err}; rollback ALSO failed ({}) — recovery files preserved in {}",
                    rb_errs.join("; "),
                    preserved_path.display()
                ))
            }
        };

        if let Some(hook) = on_before_replace {
            hook(paths);
        }

        // Remove stale WAL/SHM sidecars (propagating errors other than NotFound).
        if let Err(err) = remove_sqlite_sidecars(&live_db) {
            return Err(fail_with_rollback(err.into()));
        }

        if fail_on_file == Some("user.db") {
            return Err(fail_with_rollback(StorageError::Schema(
                "injected fault on user.db".into(),
            )));
        }
        if let Err(err) = atomic_replace_file(&staged_db, &live_db) {
            return Err(fail_with_rollback(err.into()));
        }

        for (name, dest) in config_targets {
            let src = stage_dir.join(name);
            if src.exists() {
                if fail_on_file == Some(name) {
                    return Err(fail_with_rollback(StorageError::Schema(format!(
                        "injected fault on {name}"
                    ))));
                }
                if let Err(err) = atomic_replace_file(&src, &dest) {
                    return Err(fail_with_rollback(err.into()));
                }
            }
        }

        Ok(manifest.unwrap_or(UserBackupManifest {
            format_version: 1,
            user_schema_version: ver,
            created_at_ms: 0,
            files: vec!["user.db".to_owned()],
        }))
    })();

    if !preserve_stage_for_recovery {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    res
}

/// Acquire a persistent exclusive SQLite lock on `src_path` (`locking_mode = EXCLUSIVE`),
/// checkpoint WAL cleanly (failing if another live connection keeps WAL frames busy), and write
/// a standalone verified snapshot via `VACUUM INTO` while holding exclusive ownership.
fn snapshot_sqlite_while_exclusive(src_path: &Path, dest_path: &Path) -> Result<(), StorageError> {
    if let Some(p) = dest_path.parent() {
        fs::create_dir_all(p)?;
    }
    let tmp_dest = dest_path.with_file_name("user.db.bak-pre-restore.tmp");
    if tmp_dest.exists() {
        let _ = fs::remove_file(&tmp_dest);
    }
    let tmp_dest_str = tmp_dest.to_string_lossy().into_owned();
    let backup_res = (|| -> Result<(), StorageError> {
        let src = Connection::open(src_path)?;
        src.busy_timeout(Duration::from_millis(150))?;
        // Hold an exclusive OS lock across checkpoint + VACUUM INTO until `src` is dropped.
        src.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        src.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
        let (busy, _log, _checkpointed): (i64, i64, i64) =
            src.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        if busy != 0 {
            return Err(StorageError::Schema(
                "cannot restore backup while another live SQLite connection is open".into(),
            ));
        }
        src.execute("VACUUM INTO ?1", params![tmp_dest_str])?;
        Ok(())
    })();
    if let Err(err) = backup_res {
        let _ = fs::remove_file(&tmp_dest);
        return Err(err);
    }
    UserDb::verify_candidate_file(&tmp_dest)?;
    fs::rename(&tmp_dest, dest_path)?;
    Ok(())
}

fn remove_sqlite_sidecars(db_path: &Path) -> io::Result<()> {
    for suffix in ["-wal", "-shm"] {
        let mut p = db_path.as_os_str().to_os_string();
        p.push(suffix);
        match fs::remove_file(p) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn atomic_replace_file(src: &Path, dest: &Path) -> io::Result<()> {
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p)?;
    }
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("restored");
    let tmp = dest.with_file_name(format!(".{file_name}.restore-tmp"));
    let bytes = fs::read(src)?;
    {
        let mut out = File::create(&tmp)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
    }
    fs::rename(&tmp, dest)?;
    Ok(())
}
