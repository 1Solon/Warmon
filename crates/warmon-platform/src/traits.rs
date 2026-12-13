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

/// Physical pixel rectangle in virtual desktop coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Live Warframe game window bounds and monitor metadata (`M4.2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameWindowBounds {
    pub client_rect: PixelRect,
    pub monitor_rect: PixelRect,
    pub dpi: u32,
    pub is_foreground: bool,
    pub locator_tier: String,
}

/// Captured RGBA8 frame buffer returned by `ScreenCapturer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedRgbaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub transport: CaptureTransportKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureTransportKind {
    Win32GdiBitBlt,
    WaylandExtImageCopyCapture,
    WaylandWlrScreencopy,
    LinuxPortalPipeWire,
    X11Shm,
    Fake,
    Unavailable,
}

impl CaptureTransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Win32GdiBitBlt => "Win32BitBlt",
            Self::WaylandExtImageCopyCapture => "WaylandExtImageCopyCapture",
            Self::WaylandWlrScreencopy => "WaylandWlrScreencopy",
            Self::LinuxPortalPipeWire => "LinuxPortalPipeWire",
            Self::X11Shm => "X11Shm",
            Self::Fake => "Fake",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// Track live Warframe window geometry & focus (`SetWinEventHook` on Windows, 6-tier on Linux).
pub trait GameWindowTracker: Send + Sync {
    fn current_bounds(&self) -> Option<GameWindowBounds>;
}

/// Capture a physical screen region (`PerMonitorV2` GDI `BitBlt` on Windows, 4-tier on Linux).
pub trait ScreenCapturer: Send + Sync {
    fn transport_kind(&self) -> CaptureTransportKind;
    fn capture_rect(&self, rect: PixelRect) -> Result<CapturedRgbaFrame, PlatformError>;
}

/// OS-native OCR engine seam (Windows WinRT `OcrEngine`, Linux no-op, headless fake).
pub trait SystemOcr: Send + Sync {
    fn is_available(&self) -> bool;
    fn recognize_rgba(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<Vec<String>, PlatformError>;
}

/// Maximum custom notification audio file size (`5 MiB`, `07-notifications-and-webhooks.md`).
pub const CUSTOM_SOUND_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeToastRequest {
    pub title: String,
    pub body: String,
    /// When `true`, OS toast is displayed silently because WarMon plays its own chime.
    pub silent: bool,
    pub app_id: String,
}

/// Native desktop toast notifier (Windows WinRT AUMID `WarMon.Desktop`, Linux D-Bus
/// `org.freedesktop.Notifications`, headless fake).
pub trait Notifier: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn send_toast(&self, req: &NativeToastRequest) -> Result<(), PlatformError>;
}

/// Lazy audio chime player (Built-in chime / Custom `<= 5 MiB` / OS System).
pub trait AudioPlayer: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn play_builtin_chime(&self) -> Result<(), PlatformError>;
    fn play_custom_file(&self, path: &Path) -> Result<(), PlatformError>;
}
