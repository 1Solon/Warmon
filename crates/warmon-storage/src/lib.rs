//! Dual-SQLite (`user.db` + `cache.db`) storage, atomic TOML configs, and disk caches.

use std::path::{Path, PathBuf};
use thiserror::Error;

/// Storage-layer error type.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    SerdeJson(#[from] serde_json::Error),
    #[error("toml decode error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml encode error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("schema integrity error: {0}")]
    Schema(String),
}

/// Canonical on-disk directory layout rooted at `<data_dir>`.
#[derive(Debug, Clone)]
pub struct DataPaths {
    root: PathBuf,
}

impl DataPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn user_db(&self) -> PathBuf {
        self.root.join("user.db")
    }

    pub fn cache_db(&self) -> PathBuf {
        self.root.join("cache.db")
    }

    pub fn config_toml(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn overlay_toml(&self) -> PathBuf {
        self.root.join("overlay.toml")
    }

    pub fn workspaces_toml(&self) -> PathBuf {
        self.root.join("workspaces.toml")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }

    pub fn sounds_dir(&self) -> PathBuf {
        self.root.join("sounds")
    }

    pub fn icon_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("icons")
    }

    pub fn runs_arbi_dir(&self) -> PathBuf {
        self.root.join("logs").join("runs").join("arbi")
    }

    pub fn runs_pt_dir(&self) -> PathBuf {
        self.root.join("logs").join("runs").join("pt")
    }

    pub fn ocr_debug_dir(&self) -> PathBuf {
        self.root.join("debug").join("ocr")
    }

    pub fn app_logs_dir(&self) -> PathBuf {
        self.root.join("logs").join("app")
    }

    /// Create the standard directory tree under `<data_dir>`.
    pub fn ensure_dirs(&self) -> Result<(), StorageError> {
        for dir in [
            self.root.clone(),
            self.themes_dir(),
            self.sounds_dir(),
            self.icon_cache_dir(),
            self.runs_arbi_dir(),
            self.runs_pt_dir(),
            self.app_logs_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_paths_creates_standard_layout() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = DataPaths::new(tmp.path());
        paths.ensure_dirs().expect("ensure dirs");
        assert!(paths.themes_dir().is_dir());
        assert!(paths.icon_cache_dir().is_dir());
        assert!(paths.runs_arbi_dir().is_dir());
        assert!(paths.runs_pt_dir().is_dir());
    }
}
