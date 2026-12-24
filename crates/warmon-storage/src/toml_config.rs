//! Atomic TOML config loaders and savers (`config.toml`, `overlay.toml`, `workspaces.toml`).

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Serialize, de::DeserializeOwned};

use crate::StorageError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Load a TOML file, returning `(Default::default(), None)` if missing.
/// If malformed, backs up the corrupt file to `<file>.corrupt` and returns the parse error message
/// alongside `Default::default()` so the app never crashes or gets locked out.
pub fn load_toml_or_default<T>(path: &Path) -> Result<(T, Option<String>), StorageError>
where
    T: DeserializeOwned + Default,
{
    if !path.exists() {
        return Ok((T::default(), None));
    }
    let raw = fs::read_to_string(path)?;
    match toml::from_str::<T>(&raw) {
        Ok(val) => Ok((val, None)),
        Err(err) => {
            let backup = path.with_extension("toml.corrupt");
            let _ = fs::copy(path, &backup);
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "malformed TOML config; backed up and fell back to defaults"
            );
            Ok((T::default(), Some(err.to_string())))
        }
    }
}

/// Atomically serialize and write a TOML config via unique temp-file + fsync + rename.
pub fn save_toml_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(value)?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp_path = path.with_file_name(format!(".{stem}.{pid}.{seq}.tmp"));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}
