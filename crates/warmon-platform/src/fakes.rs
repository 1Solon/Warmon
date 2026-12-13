//! Deterministic in-memory platform fakes for headless integration tests (`test-support` feature).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use warmon_domain::BootstrapContext;

use crate::PlatformError;
use crate::traits::{
    AudioPlayer, CUSTOM_SOUND_MAX_BYTES, CaptureTransportKind, CapturedRgbaFrame,
    DebugStreamSource, GameAuthToken, GameMemoryReader, GameProcessTracker, GameWindowBounds,
    GameWindowTracker, LogFileWatcher, MemoryReadError, NativeToastRequest, Notifier, PixelRect,
    ScreenCapturer, SecretStore, SystemOcr,
};

#[derive(Debug, Default)]
pub struct FakeProcessTracker {
    pub pid: Mutex<Option<u32>>,
    pub ee_log: Mutex<Option<PathBuf>>,
}

impl GameProcessTracker for FakeProcessTracker {
    fn find_warframe_pid(&self) -> Option<u32> {
        *self.pid.lock().ok()?
    }

    fn discover_ee_log_path(&self, override_path: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = override_path {
            return Some(p.to_path_buf());
        }
        self.ee_log.lock().ok()?.clone()
    }
}

#[derive(Debug, Default)]
pub struct FakeMemoryReader {
    pub auth_result: Mutex<Option<Result<GameAuthToken, MemoryReadError>>>,
    pub heap_result: Mutex<Option<Result<Vec<u8>, MemoryReadError>>>,
}

impl GameMemoryReader for FakeMemoryReader {
    fn read_authz(&self, _pid: u32) -> Result<GameAuthToken, MemoryReadError> {
        self.auth_result
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or(Err(MemoryReadError::TokenNotFound))
    }

    fn read_resident_inventory(&self, _pid: u32) -> Result<Vec<u8>, MemoryReadError> {
        self.heap_result
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or(Err(MemoryReadError::SnapshotNotFound))
    }
}

#[derive(Debug, Default)]
pub struct FakeDebugStream {
    pub available: bool,
    pub queued: Mutex<Vec<String>>,
}

impl DebugStreamSource for FakeDebugStream {
    fn is_available(&self) -> bool {
        self.available
    }

    fn poll_lines(&self) -> Vec<String> {
        self.queued
            .lock()
            .map_or_default(|mut g| std::mem::take(&mut *g))
    }
}

#[derive(Debug, Default)]
pub struct FakeLogWatcher {
    pub bootstrap: Mutex<BootstrapContext>,
    pub queued: Mutex<Vec<String>>,
}

impl LogFileWatcher for FakeLogWatcher {
    fn bootstrap_and_seek_eof(&self, _ee_log: &Path) -> Result<BootstrapContext, PlatformError> {
        Ok(self.bootstrap.lock().map_or_default(|g| g.clone()))
    }

    fn poll_new_lines(&self) -> Result<(Vec<String>, bool), PlatformError> {
        let lines = self
            .queued
            .lock()
            .map_or_default(|mut g| std::mem::take(&mut *g));
        Ok((lines, false))
    }
}

#[derive(Debug, Default)]
pub struct InMemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl SecretStore for InMemorySecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, PlatformError> {
        Ok(self.entries.lock().ok().and_then(|m| m.get(key).cloned()))
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), PlatformError> {
        if let Ok(mut m) = self.entries.lock() {
            m.insert(key.to_owned(), value.to_owned());
        }
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), PlatformError> {
        if let Ok(mut m) = self.entries.lock() {
            m.remove(key);
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct FakeGameWindowTracker {
    pub bounds: Mutex<Option<GameWindowBounds>>,
}

impl GameWindowTracker for FakeGameWindowTracker {
    fn current_bounds(&self) -> Option<GameWindowBounds> {
        self.bounds.lock().ok()?.clone()
    }
}

#[derive(Debug, Default)]
pub struct FakeScreenCapturer {
    pub next_frame: Mutex<Option<CapturedRgbaFrame>>,
}

impl ScreenCapturer for FakeScreenCapturer {
    fn transport_kind(&self) -> CaptureTransportKind {
        CaptureTransportKind::Fake
    }

    fn capture_rect(&self, rect: PixelRect) -> Result<CapturedRgbaFrame, PlatformError> {
        if let Some(f) = self.next_frame.lock().ok().and_then(|g| g.clone()) {
            return Ok(f);
        }
        Ok(CapturedRgbaFrame {
            width: rect.width.max(1),
            height: rect.height.max(1),
            rgba: vec![255u8; (rect.width.max(1) * rect.height.max(1) * 4) as usize],
            transport: CaptureTransportKind::Fake,
        })
    }
}

#[derive(Debug, Default)]
pub struct FakeSystemOcr {
    pub lines: Mutex<Vec<String>>,
}

impl SystemOcr for FakeSystemOcr {
    fn is_available(&self) -> bool {
        true
    }

    fn recognize_rgba(
        &self,
        _rgba: &[u8],
        _width: u32,
        _height: u32,
    ) -> Result<Vec<String>, PlatformError> {
        Ok(self.lines.lock().map_or_default(|g| g.clone()))
    }
}

#[derive(Debug, Default)]
pub struct FakeNotifier {
    pub sent: Mutex<Vec<NativeToastRequest>>,
}

impl Notifier for FakeNotifier {
    fn backend_name(&self) -> &'static str {
        "fake-notifier"
    }

    fn send_toast(&self, req: &NativeToastRequest) -> Result<(), PlatformError> {
        if let Ok(mut g) = self.sent.lock() {
            g.push(req.clone());
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct FakeAudioPlayer {
    pub played: Mutex<Vec<String>>,
}

impl AudioPlayer for FakeAudioPlayer {
    fn backend_name(&self) -> &'static str {
        "fake-audio"
    }

    fn play_builtin_chime(&self) -> Result<(), PlatformError> {
        if let Ok(mut g) = self.played.lock() {
            g.push("builtin".to_owned());
        }
        Ok(())
    }

    fn play_custom_file(&self, path: &Path) -> Result<(), PlatformError> {
        let meta = std::fs::metadata(path)?;
        if meta.len() > CUSTOM_SOUND_MAX_BYTES {
            return Err(PlatformError::Unsupported("exceeds 5 MiB".into()));
        }
        if let Ok(mut g) = self.played.lock() {
            g.push(path.to_string_lossy().into_owned());
        }
        Ok(())
    }
}
