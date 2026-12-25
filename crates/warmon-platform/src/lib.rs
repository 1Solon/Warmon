//! Background OS adapters (`#[cfg(windows)]` / `#[cfg(target_os = "linux")]`) and `test-support` fakes.

pub mod ipc;
pub mod log_watcher;
pub mod mem_scan;
pub mod traits;

#[cfg(any(test, feature = "test-support"))]
pub mod fakes;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

use thiserror::Error;

pub use log_watcher::{FileLogWatcher, read_bootstrap_kim_from_tail};
pub use mem_scan::{extract_best_authz_token, extract_inventory_json_from_slice};

/// Best-effort process creation timestamp for validating whether an `EE.log` file belongs to the
/// currently running game session (returns `Some` via `/proc/<pid>` on Linux).
pub fn process_started_at(pid: u32) -> Option<std::time::SystemTime> {
    #[cfg(target_os = "linux")]
    {
        std::fs::metadata(format!("/proc/{pid}"))
            .ok()
            .and_then(|m| m.modified().ok())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}
pub use traits::{
    AudioPlayer, CUSTOM_SOUND_MAX_BYTES, CaptureTransportKind, CapturedRgbaFrame,
    DebugStreamSource, GameAuthToken, GameMemoryReader, GameProcessTracker, GameWindowBounds,
    GameWindowTracker, LogFileWatcher, MemoryReadError, NativeToastRequest, Notifier, PixelRect,
    ScreenCapturer, SecretStore, SystemOcr,
};

/// Platform-layer error type.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("ipc error: {0}")]
    Ipc(String),
    #[error("memory read error: {0}")]
    Memory(#[from] MemoryReadError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported on this platform: {0}")]
    Unsupported(String),
}
