//! Narrow OS capability traits implemented in lockstep for Windows and Linux (`ADR-0001`, `ADR-0002`).

use std::path::{Path, PathBuf};

use thiserror::Error;
use warmon_domain::BootstrapContext;

use crate::PlatformError;

/// RAM-only Warframe session auth token scoped strictly to `pid` (never written to disk/keyring).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameAuthToken {
    pub pid: u32,
    pub account_id: String,
    pub nonce: String,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MemoryReadError {
    #[error("Warframe process is not running")]
    GameNotRunning,
    #[error("access denied (Warframe may be elevated)")]
    AccessDeniedElevated,
    #[error("Linux ptrace_scope / permission blocked /proc/<pid>/mem read")]
    LinuxPtraceBlocked,
    #[error("player not logged in yet")]
    NotLoggedIn,
    #[error("auth token not found in process memory")]
    TokenNotFound,
    #[error("multiple ambiguous auth tokens found with equal frequency")]
    CrumbsAmbiguous,
    #[error("resident inventory snapshot not found in process heap")]
    SnapshotNotFound,
    #[error("memory read failed: {0}")]
    Other(String),
}

/// Discovers `Warframe.x64.exe` PID and locates `EE.log` / `EE.cfg`.
pub trait GameProcessTracker: Send + Sync {
    fn find_warframe_pid(&self) -> Option<u32>;
    fn discover_ee_log_path(&self, override_path: Option<&Path>) -> Option<PathBuf>;
    fn discover_ee_cfg_path(&self, ee_log_path: &Path) -> Option<PathBuf> {
        let cfg = ee_log_path.parent()?.join("EE.cfg");
        cfg.exists().then_some(cfg)
    }
}

/// Strictly read-only process memory reader (zero `WriteProcessMemory`, zero `PTRACE_ATTACH`).
pub trait GameMemoryReader: Send + Sync {
    fn read_authz(&self, pid: u32) -> Result<GameAuthToken, MemoryReadError>;
    fn read_resident_inventory(&self, pid: u32) -> Result<Vec<u8>, MemoryReadError>;
}

/// Real-time debug output line source (Windows `DBWIN_BUFFER` / Linux `PROTON_LOG=1`).
pub trait DebugStreamSource: Send + Sync {
    fn is_available(&self) -> bool;
    fn poll_lines(&self) -> Vec<String>;
}

/// Authoritative `EE.log` bootstrap + EOF tailer preserving bare `\r` inside lines.
pub trait LogFileWatcher: Send + Sync {
    fn bootstrap_and_seek_eof(&self, ee_log: &Path) -> Result<BootstrapContext, PlatformError>;
    fn poll_new_lines(&self) -> Result<(Vec<String>, bool), PlatformError>;
}

/// OS keyring / credential store for WFM JWT (`wfm.session`) and webhook URLs (`webhook.<id>.url`).
/// DE session `nonce` MUST NEVER be stored here.
pub trait SecretStore: Send + Sync {
    fn get_secret(&self, key: &str) -> Result<Option<String>, PlatformError>;
    fn set_secret(&self, key: &str, value: &str) -> Result<(), PlatformError>;
    fn delete_secret(&self, key: &str) -> Result<(), PlatformError>;
}
