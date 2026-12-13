//! Cross-platform background OS adapters (`#[cfg(windows)]` / `#[cfg(target_os = "linux")]`)
//! and `test-support` in-memory fakes.

pub mod ipc;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

#[cfg(any(test, feature = "test-support"))]
pub mod fakes;

use thiserror::Error;

/// Platform adapter error type.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ipc error: {0}")]
    Ipc(String),
    #[error("platform capability unavailable: {0}")]
    Unavailable(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
}
