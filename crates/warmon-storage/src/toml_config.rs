//! Atomic TOML config loaders and savers (`config.toml`, `overlay.toml`, `workspaces.toml`).

use std::fs;
use std::io::Write as _;
use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};

use crate::StorageError;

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

/// Atomically serialize and write a TOML config via temp-file + fsync + rename.
pub fn save_toml_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(value)?;
    let tmp_path = path.with_extension("toml.tmp");
    {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
}
