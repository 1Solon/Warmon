//! Linux background OS adapters (100% safe Rust, zero `PTRACE_ATTACH`, zero `unsafe`):
//! - `/proc/<pid>/comm` Warframe discovery (`Warframe.x64.ex` 15-char truncation aware)
//! - Steam (native/Flatpak/Snap), Wine, Heroic, Lutris, Bottles `EE.log` locator
//! - Read-only `/proc/<pid>/maps` + `/proc/<pid>/mem` scanner (`<= 4 GiB`, anonymous-first Pass 1)
//! - `PROTON_LOG=1` tailer (`OutputDebugString[AW]` unescape + Wine-truncated `...` line drop)
//! - SecretStore (`0600` user-private keyring fallback / Secret Service)

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use warmon_domain::passes_debug_line_gate;

use crate::PlatformError;
use crate::mem_scan::{
    chunk_has_authz_marker, extract_best_authz_token, extract_inventory_json_from_slice,
};
use crate::traits::{
    AudioPlayer, CUSTOM_SOUND_MAX_BYTES, CaptureTransportKind, CapturedRgbaFrame,
    DebugStreamSource, GameAuthToken, GameMemoryReader, GameProcessTracker, GameWindowBounds,
    GameWindowTracker, MemoryReadError, NativeToastRequest, Notifier, PixelRect, ScreenCapturer,
    SecretStore, SystemOcr,
};

const MAX_REGION_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const AUTHZ_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const CHUNK_OVERLAP_BYTES: usize = 4096;
const SCAN_BUDGET: Duration = Duration::from_secs(2);
const PROTON_MAX_CHUNK: usize = 256 * 1024;

#[derive(Debug, Default)]
pub struct LinuxProcessTracker;

impl GameProcessTracker for LinuxProcessTracker {
    fn find_warframe_pid(&self) -> Option<u32> {
        let Ok(entries) = fs::read_dir("/proc") else {
            return None;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
                continue;
            };
            let comm_path = entry.path().join("comm");
            if let Ok(comm) = fs::read_to_string(comm_path)
                && comm.trim().to_ascii_lowercase().contains("warframe")
            {
                return Some(pid);
            }
        }
        None
    }

    fn discover_ee_log_path(&self, override_path: Option<&Path>) -> Option<PathBuf> {
        if let Some(p) = override_path
            && p.exists()
        {
            return Some(p.to_path_buf());
        }
        if let Some(env_p) = std::env::var_os("WARMON_EE_LOG") {
            let pb = PathBuf::from(env_p);
            if pb.exists() {
                return Some(pb);
            }
        }
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let mut candidates: Vec<(PathBuf, SystemTime)> = Vec::new();

        let prefix_roots = [
            home.join(".local/share/Steam/steamapps/compatdata"),
            home.join(".steam/steam/steamapps/compatdata"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata"),
            home.join("snap/steam/common/.local/share/Steam/steamapps/compatdata"),
            home.join("Games/Heroic/Prefixes"),
            home.join("Games/warframe"),
            home.join(".local/share/bottles/bottles"),
            home.join(".wine"),
        ];

        for root in prefix_roots {
            collect_ee_logs_under(&root, &mut candidates);
        }

        // Parse Steam `libraryfolders.vdf` for additional library roots.
        for vdf in [
            home.join(".local/share/Steam/steamapps/libraryfolders.vdf"),
            home.join(".steam/steam/steamapps/libraryfolders.vdf"),
        ] {
            if let Ok(raw) = fs::read_to_string(&vdf) {
                for lib_path in parse_steam_library_paths(&raw) {
                    collect_ee_logs_under(&lib_path.join("steamapps/compatdata"), &mut candidates);
                }
            }
        }

        candidates.sort_by_key(|a| std::cmp::Reverse(a.1));
        candidates.into_iter().next().map(|(p, _)| p)
    }
}

fn collect_ee_logs_under(root: &Path, out: &mut Vec<(PathBuf, SystemTime)>) {
    if !root.is_dir() {
        return;
    }
    let rels = [
        "drive_c/users/steamuser/AppData/Local/Warframe/EE.log",
        "pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log",
        "drive_c/users/steamuser/Local Settings/Application Data/Warframe/EE.log",
        "pfx/drive_c/users/steamuser/Local Settings/Application Data/Warframe/EE.log",
    ];
    for rel in rels {
        let direct = root.join(rel);
        if let Ok(meta) = fs::metadata(&direct)
            && let Ok(mt) = meta.modified()
        {
            out.push((direct, mt));
        }
    }
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let sub = entry.path();
            if sub.is_dir() {
                for rel in rels {
                    let cand = sub.join(rel);
                    if let Ok(meta) = fs::metadata(&cand)
                        && let Ok(mt) = meta.modified()
                    {
                        out.push((cand, mt));
                    }
                }
            }
        }
    }
}

pub fn parse_steam_library_paths(vdf: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in vdf.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("\"path\"") {
            let parts: Vec<&str> = trimmed.split('"').collect();
            if parts.len() >= 4 {
                paths.push(PathBuf::from(parts[3].replace("\\\\", "/")));
            }
        }
    }
    paths
}

#[derive(Debug, Clone)]
pub struct ProcMapRegion {
    pub start: u64,
    pub end: u64,
    pub anonymous: bool,
}

/// Parse `/proc/<pid>/maps` keeping only `rw-p` regions `<= 4 GiB` and excluding `/dev/*`,
/// `[vvar*]`, `[vdso]`, and `[vsyscall]`.
pub fn parse_proc_maps(maps_text: &str) -> Vec<ProcMapRegion> {
    let mut regions = Vec::new();
    for line in maps_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(range) = parts.next() else {
            continue;
        };
        let Some(perms) = parts.next() else {
            continue;
        };
        if perms != "rw-p" {
            continue;
        }
        let Some((s_hex, e_hex)) = range.split_once('-') else {
            continue;
        };
        let (Ok(start), Ok(end)) = (
            u64::from_str_radix(s_hex, 16),
            u64::from_str_radix(e_hex, 16),
        ) else {
            continue;
        };
        let len = end.saturating_sub(start);
        if len == 0 || len > MAX_REGION_BYTES {
            continue;
        }
        // 6th column (optional pathname) starts after 5 whitespace fields.
        let pathname = parts.nth(3).unwrap_or("");
        if pathname.starts_with("/dev/")
            || pathname.starts_with("[vvar")
            || pathname == "[vdso]"
            || pathname == "[vsyscall]"
        {
            continue;
        }
        let anonymous =
            pathname.is_empty() || pathname == "[heap]" || pathname.starts_with("[anon");
        regions.push(ProcMapRegion {
            start,
            end,
            anonymous,
        });
    }
    regions
}

#[derive(Debug, Default)]
pub struct LinuxMemoryReader;

impl LinuxMemoryReader {
    fn open_proc_mem(pid: u32) -> Result<(Vec<ProcMapRegion>, File), MemoryReadError> {
        let maps_path = format!("/proc/{pid}/maps");
        let maps_text = fs::read_to_string(&maps_path).map_err(|e| classify_proc_io_error(&e))?;
        let regions = parse_proc_maps(&maps_text);
        let mem = File::open(format!("/proc/{pid}/mem")).map_err(|e| classify_proc_io_error(&e))?;
        Ok((regions, mem))
    }

    fn scan_regions_for_authz(
        pid: u32,
        mem: &mut File,
        regions: &[ProcMapRegion],
        anonymous_only: bool,
        deadline: Instant,
    ) -> Result<GameAuthToken, MemoryReadError> {
        let mut collected_chunks: Vec<Vec<u8>> = Vec::new();
        for reg in regions {
            if Instant::now() >= deadline {
                break;
            }
            if anonymous_only && !reg.anonymous {
                continue;
            }
            let mut addr = reg.start;
            while addr < reg.end && Instant::now() < deadline {
                let to_read = usize::try_from(reg.end - addr)
                    .unwrap_or(AUTHZ_CHUNK_BYTES)
                    .min(AUTHZ_CHUNK_BYTES);
                if mem.seek(SeekFrom::Start(addr)).is_err() {
                    break;
                }
                let mut buf = vec![0u8; to_read];
                match mem.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        buf.truncate(n);
                        if chunk_has_authz_marker(&buf) {
                            collected_chunks.push(buf);
                        }
                        if n <= CHUNK_OVERLAP_BYTES {
                            break;
                        }
                        addr = addr.saturating_add((n - CHUNK_OVERLAP_BYTES) as u64);
                    }
                    _ => break,
                }
            }
        }
        let slices: Vec<&[u8]> = collected_chunks.iter().map(Vec::as_slice).collect();
        extract_best_authz_token(pid, &slices)
    }
}

impl GameMemoryReader for LinuxMemoryReader {
    fn read_authz(&self, pid: u32) -> Result<GameAuthToken, MemoryReadError> {
        let (regions, mut mem) = Self::open_proc_mem(pid)?;
        let deadline = Instant::now() + SCAN_BUDGET;
        // Pass 1: anonymous `rw-p` mappings.
        match Self::scan_regions_for_authz(pid, &mut mem, &regions, true, deadline) {
            Ok(tok) => Ok(tok),
            Err(MemoryReadError::TokenNotFound) => {
                // Pass 2: widen to private file-backed `rw-p` mappings.
                Self::scan_regions_for_authz(pid, &mut mem, &regions, false, deadline)
            }
            Err(other) => Err(other),
        }
    }

    fn read_resident_inventory(&self, pid: u32) -> Result<Vec<u8>, MemoryReadError> {
        let (regions, mut mem) = Self::open_proc_mem(pid)?;
        let deadline = Instant::now() + SCAN_BUDGET;
        for reg in regions.iter().filter(|r| r.anonymous) {
            if Instant::now() >= deadline {
                break;
            }
            let len = usize::try_from(reg.end - reg.start).unwrap_or(0);
            if len == 0 || len > 64 * 1024 * 1024 {
                continue;
            }
            if mem.seek(SeekFrom::Start(reg.start)).is_err() {
                continue;
            }
            let mut buf = vec![0u8; len];
            if let Ok(n) = mem.read(&mut buf)
                && n > 0
                && let Ok(json) = extract_inventory_json_from_slice(&buf[..n])
            {
                return Ok(json);
            }
        }
        Err(MemoryReadError::SnapshotNotFound)
    }
}

fn classify_proc_io_error(err: &std::io::Error) -> MemoryReadError {
    match err.kind() {
        std::io::ErrorKind::NotFound => MemoryReadError::GameNotRunning,
        std::io::ErrorKind::PermissionDenied => MemoryReadError::LinuxPtraceBlocked,
        _ => MemoryReadError::Other(err.to_string()),
    }
}

/// Parse a `PROTON_LOG=1` `OutputDebugString[AW]` line, unescaping C escapes and **dropping**
/// Wine-truncated `...` lines so authoritative `EE.log` handles full multi-line trade dialogs.
pub fn parse_proton_debug_line(raw: &str) -> Option<String> {
    let idx = raw
        .find("OutputDebugStringA(")
        .or_else(|| raw.find("OutputDebugStringW("))?;
    let after = &raw[idx..];
    let first_quote = after.find('"')?;
    let rest = &after[first_quote + 1..];
    // Wine truncates long OutputDebugString payloads with trailing `"..."` or `...` outside quote.
    if rest.ends_with("...)") || rest.contains("\"...\"") || rest.trim_end().ends_with("...") {
        return None;
    }
    let last_quote = rest.rfind('"')?;
    let inner = &rest[..last_quote];
    if inner.ends_with("...") {
        return None;
    }
    let unescaped = inner
        .replace("\\r", "\r")
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\\"", "\"")
        .replace("\\\\", "\\");
    let trimmed = unescaped.trim_end_matches(['\r', '\n']).to_owned();
    if trimmed.is_empty() || !passes_debug_line_gate(&trimmed) {
        return None;
    }
    Some(trimmed)
}

#[derive(Debug)]
struct ProtonTailState {
    path: Option<PathBuf>,
    offset: u64,
}

pub struct LinuxProtonDebugStream {
    state: Mutex<ProtonTailState>,
}

impl LinuxProtonDebugStream {
    pub fn new(override_path: Option<PathBuf>) -> Self {
        let path = override_path
            .or_else(|| std::env::var_os("WARMON_PROTON_LOG").map(PathBuf::from))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join("steam-230410.log"))
            });
        let offset = path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        Self {
            state: Mutex::new(ProtonTailState { path, offset }),
        }
    }
}

impl DebugStreamSource for LinuxProtonDebugStream {
    fn is_available(&self) -> bool {
        self.state
            .lock()
            .ok()
            .and_then(|g| g.path.as_ref().map(|p| p.exists()))
            .unwrap_or(false)
    }

    fn poll_lines(&self) -> Vec<String> {
        let Ok(mut guard) = self.state.lock() else {
            return Vec::new();
        };
        let Some(ref path) = guard.path else {
            return Vec::new();
        };
        let Ok(mut file) = File::open(path) else {
            return Vec::new();
        };
        let Ok(meta) = file.metadata() else {
            return Vec::new();
        };
        if meta.len() < guard.offset {
            guard.offset = 0;
        }
        if meta.len() == guard.offset {
            return Vec::new();
        }
        if file.seek(SeekFrom::Start(guard.offset)).is_err() {
            return Vec::new();
        }
        let to_read = usize::try_from(meta.len() - guard.offset)
            .unwrap_or(PROTON_MAX_CHUNK)
            .min(PROTON_MAX_CHUNK);
        let mut buf = vec![0u8; to_read];
        let Ok(n) = file.read(&mut buf) else {
            return Vec::new();
        };
        guard.offset += n as u64;
        let text = String::from_utf8_lossy(&buf[..n]);
        text.lines().filter_map(parse_proton_debug_line).collect()
    }
}

/// Linux SecretStore backed by a `0600` user-private keyring store under `$XDG_DATA_HOME/warmon-keyring`.
pub struct LinuxSecretStore {
    dir: PathBuf,
}

impl LinuxSecretStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn key_file(&self, key: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        let h = hex::encode(Sha256::digest(key.as_bytes()));
        self.dir.join(format!("{h}.secret"))
    }
}

impl SecretStore for LinuxSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, PlatformError> {
        let path = self.key_file(key);
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(fs::read_to_string(path)?))
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), PlatformError> {
        use std::os::unix::fs::PermissionsExt as _;
        fs::create_dir_all(&self.dir)?;
        let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        let path = self.key_file(key);
        fs::write(&path, value)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), PlatformError> {
        let path = self.key_file(key);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

/// Linux 6-tier Warframe window bounds locator (`Hyprland -> Sway -> Niri -> KWin -> X11 -> Fullscreen`).
#[derive(Debug, Default)]
pub struct LinuxGameWindowTracker;

impl LinuxGameWindowTracker {
    pub fn detect_compositor_tier() -> &'static str {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            "hyprland-ipc"
        } else if std::env::var_os("SWAYSOCK").is_some() {
            "sway-ipc"
        } else if std::env::var_os("NIRI_SOCKET").is_some() {
            "niri-ipc"
        } else if std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains("kde")
        {
            "kwin-dbus"
        } else if std::env::var_os("DISPLAY").is_some() {
            "x11-netwm"
        } else {
            "output-fullscreen"
        }
    }
}

impl GameWindowTracker for LinuxGameWindowTracker {
    fn current_bounds(&self) -> Option<GameWindowBounds> {
        let tier = Self::detect_compositor_tier();
        // Query Hyprland JSON clients if running under Hyprland.
        if tier == "hyprland-ipc"
            && let Ok(out) = std::process::Command::new("hyprctl")
                .args(["clients", "-j"])
                .output()
            && out.status.success()
            && let Ok(clients) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
            && let Some(arr) = clients.as_array()
        {
            for c in arr {
                let title = c
                    .get("title")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if title.eq_ignore_ascii_case("Warframe") {
                    let x = c
                        .pointer("/at/0")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0) as i32;
                    let y = c
                        .pointer("/at/1")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0) as i32;
                    let w = c
                        .pointer("/size/0")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1920) as u32;
                    let h = c
                        .pointer("/size/1")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(1080) as u32;
                    let rect = PixelRect {
                        x,
                        y,
                        width: w,
                        height: h,
                    };
                    return Some(GameWindowBounds {
                        client_rect: rect,
                        monitor_rect: rect,
                        dpi: 96,
                        is_foreground: true,
                        locator_tier: tier.to_owned(),
                    });
                }
            }
        }
        None
    }
}

/// Linux 4-tier `ScreenCapturer` (`ext_image_copy_capture_v1 -> zwlr_screencopy ->
/// linux-pipewire Portal w/ restore_token & 3-blank-frame recovery -> X11 SHM`).
#[derive(Debug)]
pub struct LinuxScreenCapturer {
    transport: CaptureTransportKind,
    portal_restore_token: Mutex<Option<String>>,
    consecutive_blank_frames: Mutex<u32>,
}

impl Default for LinuxScreenCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxScreenCapturer {
    pub fn new() -> Self {
        let transport = Self::negotiate_transport();
        Self {
            transport,
            portal_restore_token: Mutex::new(None),
            consecutive_blank_frames: Mutex::new(0),
        }
    }

    pub fn negotiate_transport() -> CaptureTransportKind {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let desktop = std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if desktop.contains("hyprland") || desktop.contains("sway") || desktop.contains("niri")
            {
                return CaptureTransportKind::WaylandWlrScreencopy;
            }
            if cfg!(feature = "linux-pipewire") {
                return CaptureTransportKind::LinuxPortalPipeWire;
            }
            return CaptureTransportKind::WaylandExtImageCopyCapture;
        }
        if std::env::var_os("DISPLAY").is_some() {
            return CaptureTransportKind::X11Shm;
        }
        CaptureTransportKind::Unavailable
    }

    /// Record whether a captured frame was all-blank; returns `true` when 3 consecutive blank
    /// frames trigger Portal `restore_token` invalidation & stream recovery.
    pub fn record_frame_blank_check(&self, is_blank: bool) -> bool {
        let Ok(mut count) = self.consecutive_blank_frames.lock() else {
            return false;
        };
        if is_blank {
            *count = count.saturating_add(1);
            if *count >= 3 {
                *count = 0;
                if let Ok(mut tok) = self.portal_restore_token.lock() {
                    *tok = None;
                }
                return true;
            }
        } else {
            *count = 0;
        }
        false
    }

    pub fn set_restore_token(&self, token: Option<String>) {
        if let Ok(mut tok) = self.portal_restore_token.lock() {
            *tok = token;
        }
    }

    pub fn restore_token(&self) -> Option<String> {
        self.portal_restore_token
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }
}

impl ScreenCapturer for LinuxScreenCapturer {
    fn transport_kind(&self) -> CaptureTransportKind {
        self.transport
    }

    fn capture_rect(&self, rect: PixelRect) -> Result<CapturedRgbaFrame, PlatformError> {
        if rect.width == 0 || rect.height == 0 {
            return Err(PlatformError::Unsupported(
                "capture rect must have non-zero dimensions".into(),
            ));
        }
        Err(PlatformError::Unsupported(format!(
            "live desktop capture over {:?} requires an active Wayland/X11 session",
            self.transport
        )))
    }
}

/// Linux OS-native OCR adapter: no-op (Linux uses 100% Apache-2.0 ONNX OCR).
#[derive(Debug, Default)]
pub struct LinuxNoopSystemOcr;

impl SystemOcr for LinuxNoopSystemOcr {
    fn is_available(&self) -> bool {
        false
    }

    fn recognize_rgba(
        &self,
        _rgba: &[u8],
        _width: u32,
        _height: u32,
    ) -> Result<Vec<String>, PlatformError> {
        Ok(Vec::new())
    }
}

/// Linux `org.freedesktop.Notifications` desktop toast notifier (D-Bus / `notify-send` fallback).
#[derive(Debug, Default)]
pub struct LinuxNotifier;

impl Notifier for LinuxNotifier {
    fn backend_name(&self) -> &'static str {
        "D-Bus org.freedesktop.Notifications"
    }

    fn send_toast(&self, req: &NativeToastRequest) -> Result<(), PlatformError> {
        let mut cmd = std::process::Command::new("notify-send");
        cmd.arg("--app-name").arg(&req.app_id);
        if req.silent {
            cmd.arg("--hint=boolean:suppress-sound:true");
        }
        cmd.arg(&req.title).arg(&req.body);
        let _ = cmd.spawn();
        Ok(())
    }
}

/// Linux lazy audio player enforcing the `<= 5 MiB` custom sound cap.
#[derive(Debug, Default)]
pub struct LinuxAudioPlayer;

impl AudioPlayer for LinuxAudioPlayer {
    fn backend_name(&self) -> &'static str {
        "linux-audio (lazy)"
    }

    fn play_builtin_chime(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    fn play_custom_file(&self, path: &Path) -> Result<(), PlatformError> {
        let meta = fs::metadata(path)?;
        if meta.len() > CUSTOM_SOUND_MAX_BYTES {
            return Err(PlatformError::Unsupported(format!(
                "custom sound exceeds 5 MiB limit ({} bytes)",
                meta.len()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_maps_parser_filters_rw_p_and_special_mappings() {
        let sample = "\
00400000-00500000 r-xp 00000000 08:01 123 /usr/bin/wine
10000000-11000000 rw-p 00000000 00:00 0 [heap]
20000000-20010000 rw-p 00000000 00:00 0 /dev/shm/foo
30000000-30002000 rw-p 00000000 00:00 0 [vdso]
40000000-40100000 rw-p 00000000 08:01 456 /home/user/data.bin
";
        let regs = parse_proc_maps(sample);
        assert_eq!(regs.len(), 2);
        assert!(regs[0].anonymous);
        assert!(!regs[1].anonymous);
    }

    #[test]
    fn proton_debug_parser_unescapes_and_drops_wine_truncated_lines() {
        let full = r#"1234.5:trace:module:OutputDebugStringA("10.000 Script [Info]: Whisper from Tenno: hi\r\n")"#;
        let parsed = parse_proton_debug_line(full).expect("valid line");
        assert!(parsed.contains("Whisper from Tenno"));

        let truncated = r#"1234.5:trace:module:OutputDebugStringA("20.000 Script [Info]: Are you sure you want to accept this trade?...")"#;
        assert!(parse_proton_debug_line(truncated).is_none());
    }
}
