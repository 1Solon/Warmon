//! Verified `.zip` `User Backup` & Restore (`M6.2`–`M6.3`, `08-imports-backups-and-privacy.md`):
//! - Uses SQLite Online Backup API (`UserDb::backup_to`) so live WAL writers never corrupt backups
//! - Packages `user.db`, TOML configs (`config.toml`, `overlay.toml`, `workspaces.toml`), and `manifest.json`
//! - Verified restore rejects zip-slip (`..`, absolute paths), rejects Unix symlinks, verifies
//!   `PRAGMA quick_check` + `user_version <= CURRENT_SCHEMA_VERSION`, and preserves `user.db.bak-pre-restore`.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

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
/// corrupt SQLite files, and future schema versions, and saving `user.db.bak-pre-restore`.
pub fn restore_user_backup_zip(
    zip_path: &Path,
    paths: &DataPaths,
) -> Result<UserBackupManifest, StorageError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| StorageError::Schema(format!("invalid backup zip: {e}")))?;

    let stage_dir = paths.root().join(".restore-stage");
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)?;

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
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(StorageError::Schema(format!(
                "zip-slip path rejected in backup: {name}"
            )));
        }
        // Reject Unix symlinks (`S_IFLNK = 0o120000`).
        if let Some(mode) = entry.unix_mode()
            && (mode & 0o170_000) == 0o120_000
        {
            let _ = fs::remove_dir_all(&stage_dir);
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
            let _ = fs::remove_dir_all(&stage_dir);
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
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(StorageError::Schema("backup zip missing user.db".into()));
    }

    let staged_db = stage_dir.join("user.db");
    let ver = UserDb::verify_candidate_file(&staged_db)?;
    if ver > CURRENT_USER_SCHEMA_VERSION {
        let _ = fs::remove_dir_all(&stage_dir);
        return Err(StorageError::Schema(format!(
            "backup schema version {ver} is newer than supported {CURRENT_USER_SCHEMA_VERSION}"
        )));
    }

    // Preserve pre-restore backup before swapping live `user.db`.
    let live_db = paths.user_db();
    if live_db.exists() {
        let pre_restore = live_db.with_file_name("user.db.bak-pre-restore");
        fs::copy(&live_db, &pre_restore)?;
    }
    copy_overwrite(&staged_db, &live_db)?;
    for (name, dest) in [
        ("config.toml", paths.config_toml()),
        ("overlay.toml", paths.overlay_toml()),
        ("workspaces.toml", paths.workspaces_toml()),
    ] {
        let src = stage_dir.join(name);
        if src.exists() {
            copy_overwrite(&src, &dest)?;
        }
    }
    let _ = fs::remove_dir_all(&stage_dir);

    Ok(manifest.unwrap_or(UserBackupManifest {
        format_version: 1,
        user_schema_version: ver,
        created_at_ms: 0,
        files: vec!["user.db".to_owned()],
    }))
}

fn copy_overwrite(src: &Path, dest: &Path) -> io::Result<()> {
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p)?;
    }
    fs::copy(src, dest)?;
    Ok(())
}
