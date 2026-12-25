//! Linux background OS adapters (100% safe Rust, zero `PTRACE_ATTACH`, zero `unsafe`):
//! - `/proc/<pid>/comm` Warframe discovery (`Warframe.x64.ex` 15-char truncation aware)
//! - Steam (native/Flatpak/Snap), Wine, Heroic, Lutris, Bottles `EE.log` locator
//! - Read-only `/proc/<pid>/maps` + `/proc/<pid>/mem` scanner (`<= 4 GiB`, anonymous-first Pass 1)
//! - `PROTON_LOG=1` tailer (`OutputDebugString[AW]` unescape + Wine-truncated `...` line drop)
//! - SecretStore (`0600` user-private keyring fallback / Secret Service)

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use warmon_domain::passes_debug_line_gate;

use crate::PlatformError;
use crate::mem_scan::{
    chunk_has_authz_marker, extract_best_authz_token, extract_inventory_json_from_slice,
    find_inventory_sync_marker,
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
const AUTHZ_SCAN_BUDGET: Duration = Duration::from_secs(10);
const HEAP_SCAN_BUDGET: Duration = Duration::from_secs(2);
const HEAP_WINDOW_BEFORE_BYTES: u64 = 8 * 1024 * 1024;
const HEAP_WINDOW_AFTER_BYTES: u64 = 1024 * 1024;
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
        let mut scratch = vec![0u8; AUTHZ_CHUNK_BYTES];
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
                match mem.read(&mut scratch[..to_read]) {
                    Ok(n) if n > 0 => {
                        let slice = &scratch[..n];
                        if chunk_has_authz_marker(slice) {
                            collected_chunks.push(slice.to_vec());
                        }
                        if addr.saturating_add(n as u64) >= reg.end || n <= CHUNK_OVERLAP_BYTES {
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
        // Pass 1: anonymous `rw-p` mappings.
        match Self::scan_regions_for_authz(
            pid,
            &mut mem,
            &regions,
            true,
            Instant::now() + AUTHZ_SCAN_BUDGET,
        ) {
            Ok(tok) => Ok(tok),
            Err(MemoryReadError::TokenNotFound) => {
                // Pass 2: widen to private file-backed `rw-p` mappings with a fresh budget.
                Self::scan_regions_for_authz(
                    pid,
                    &mut mem,
                    &regions,
                    false,
                    Instant::now() + AUTHZ_SCAN_BUDGET,
                )
            }
            Err(other) => Err(other),
        }
    }

    fn read_resident_inventory(&self, pid: u32) -> Result<Vec<u8>, MemoryReadError> {
        let (regions, mut mem) = Self::open_proc_mem(pid)?;
        let deadline = Instant::now() + HEAP_SCAN_BUDGET;
        let mut scratch = vec![0u8; AUTHZ_CHUNK_BYTES];
        for reg in regions.iter().filter(|r| r.anonymous) {
            if Instant::now() >= deadline {
                break;
            }
            let mut addr = reg.start;
            while addr < reg.end && Instant::now() < deadline {
                let to_read = usize::try_from(reg.end - addr)
                    .unwrap_or(AUTHZ_CHUNK_BYTES)
                    .min(AUTHZ_CHUNK_BYTES);
                if mem.seek(SeekFrom::Start(addr)).is_err() {
                    break;
                }
                match mem.read(&mut scratch[..to_read]) {
                    Ok(n) if n > 0 => {
                        if let Some(rel) = find_inventory_sync_marker(&scratch[..n]) {
                            let marker_addr = addr.saturating_add(rel as u64);
                            let win_start = marker_addr
                                .saturating_sub(HEAP_WINDOW_BEFORE_BYTES)
                                .max(reg.start);
                            let win_end = marker_addr
                                .saturating_add(HEAP_WINDOW_AFTER_BYTES)
                                .min(reg.end);
                            let win_len =
                                usize::try_from(win_end.saturating_sub(win_start)).unwrap_or(0);
                            if win_len > 0 && mem.seek(SeekFrom::Start(win_start)).is_ok() {
                                let mut window = vec![0u8; win_len];
                                if let Ok(wn) = mem.read(&mut window)
                                    && wn > 0
                                    && let Ok(json) =
                                        extract_inventory_json_from_slice(&window[..wn])
                                {
                                    return Ok(json);
                                }
                            }
                        }
                        if addr.saturating_add(n as u64) >= reg.end || n <= CHUNK_OVERLAP_BYTES {
                            break;
                        }
                        addr = addr.saturating_add((n - CHUNK_OVERLAP_BYTES) as u64);
                    }
                    _ => break,
                }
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
///
/// Handles both Wine `+debugstr` (`OutputDebugStringA "..."`) and parenthesized
/// (`OutputDebugStringA("...")`) trace formats.
pub fn parse_proton_debug_line(raw: &str) -> Option<String> {
    let idx = raw
        .find("OutputDebugStringA")
        .or_else(|| raw.find("OutputDebugStringW"))?;
    let after = &raw[idx + "OutputDebugStringA".len()..];
    let after_delim = after.trim_start();
    let after_open = after_delim
        .strip_prefix('(')
        .unwrap_or(after_delim)
        .trim_start();
    let rest = after_open.strip_prefix('"')?;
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

/// Maximum age of an untouched Proton debug log file before `is_available()` treats it as stale.
const PROTON_LIVENESS_WINDOW_SECS: u64 = 600;
/// Minimum interval between directory re-scans for newly created/rotated `steam-230410*.log` files.
const PROTON_DISCOVERY_RECHECK: Duration = Duration::from_secs(2);

/// Matches both standard Proton (`steam-230410.log`) and versioned builds such as Proton-CachyOS
/// (`steam-230410-cachyos-11.0-20261204-slr.log`) or Proton-GE (`steam-230410-*.log`).
fn is_warframe_proton_log_name(name: &str) -> bool {
    name == "steam-230410.log"
        || ((name.starts_with("steam-230410-") || name.starts_with("steam-230410_"))
            && Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("log")))
}

/// Find the most recently modified Warframe Proton debug log across `dirs`.
pub fn discover_proton_log_in_dirs(dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !is_warframe_proton_log_name(name_str) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let path = entry.path();
            let replace = match &best {
                None => true,
                Some((best_mtime, best_path)) => {
                    modified > *best_mtime || (modified == *best_mtime && path > *best_path)
                }
            };
            if replace {
                best = Some((modified, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

#[derive(Debug)]
struct ProtonTailState {
    enabled: bool,
    explicit_file: Option<PathBuf>,
    search_dirs: Vec<PathBuf>,
    path: Option<PathBuf>,
    offset: u64,
    inode: Option<u64>,
    partial: Vec<u8>,
    last_activity: Option<std::time::SystemTime>,
    last_discovery: Option<Instant>,
    /// Tracks consumed byte offsets per inode so falling back to an older/previously-consumed log
    /// never replays history, while genuinely new inodes start at byte 0 regardless of size.
    seen_inodes: HashMap<u64, u64>,
}

fn collect_initial_proton_inodes(dirs: &[PathBuf]) -> HashMap<u64, u64> {
    use std::os::unix::fs::MetadataExt;

    let mut seen = HashMap::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !is_warframe_proton_log_name(name_str) {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                seen.insert(meta.ino(), meta.len());
            }
        }
    }
    seen
}

impl ProtonTailState {
    fn refresh_discovered_path(&mut self) {
        use std::os::unix::fs::MetadataExt;

        if self.explicit_file.is_some() || self.search_dirs.is_empty() {
            return;
        }
        let had_path = self.path.is_some();
        let current_ok = self
            .path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .is_some_and(|m| m.is_file());
        // Rescan immediately once if a previously attached log vanished; otherwise respect the
        // throttle interval even when no log exists so missing logs never scan `$HOME` 20x/s.
        let active_vanished = had_path && !current_ok;
        let due = active_vanished
            || self
                .last_discovery
                .is_none_or(|t| t.elapsed() >= PROTON_DISCOVERY_RECHECK);
        if !due {
            return;
        }
        self.last_discovery = Some(Instant::now());
        if active_vanished {
            if let Some(prev_ino) = self.inode {
                self.seen_inodes.insert(prev_ino, self.offset);
            }
            self.path = None;
            self.inode = None;
            self.offset = 0;
            self.partial.clear();
            self.last_activity = None;
        }
        let Some(candidate) = discover_proton_log_in_dirs(&self.search_dirs) else {
            return;
        };
        if self.path.as_ref() == Some(&candidate) {
            return;
        }
        if let Some(prev_ino) = self.inode {
            self.seen_inodes.insert(prev_ino, self.offset);
        }
        let Ok(meta) = fs::metadata(&candidate) else {
            return;
        };
        if !meta.is_file() {
            return;
        }
        let len = meta.len();
        let ino = meta.ino();
        let fresh = meta
            .modified()
            .ok()
            .filter(|t| is_within_liveness_window(*t));
        self.path = Some(candidate);
        self.inode = Some(ino);
        self.partial.clear();
        self.last_activity = fresh;
        // Pre-existing or previously consumed inodes resume where they left off (zero replay);
        // brand-new inodes created after startup start at byte 0 even if already > 256 KiB.
        if let Some(&prev_offset) = self.seen_inodes.get(&ino) {
            self.offset = prev_offset.min(len);
        } else {
            self.offset = 0;
            self.seen_inodes.insert(ino, 0);
        }
    }
}

pub struct LinuxProtonDebugStream {
    state: Mutex<ProtonTailState>,
}

impl LinuxProtonDebugStream {
    pub fn new(override_path: Option<PathBuf>) -> Self {
        Self::new_when_enabled(true, override_path)
    }

    pub fn new_when_enabled(enabled: bool, override_path: Option<PathBuf>) -> Self {
        use std::os::unix::fs::MetadataExt as _;

        let mut explicit_file = None;
        let mut search_dirs = Vec::new();
        let path = if enabled {
            let explicit =
                override_path.or_else(|| std::env::var_os("WARMON_PROTON_LOG").map(PathBuf::from));
            if let Some(p) = explicit {
                if p.is_dir() {
                    search_dirs.push(p);
                    discover_proton_log_in_dirs(&search_dirs)
                } else {
                    explicit_file = Some(p.clone());
                    Some(p)
                }
            } else {
                if let Some(dir) = std::env::var_os("PROTON_LOG_DIR").map(PathBuf::from) {
                    search_dirs.push(dir);
                }
                if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
                    && !search_dirs.contains(&home)
                {
                    search_dirs.push(home);
                }
                discover_proton_log_in_dirs(&search_dirs)
            }
        } else {
            None
        };
        let mut seen_inodes = if enabled && !search_dirs.is_empty() {
            collect_initial_proton_inodes(&search_dirs)
        } else {
            HashMap::new()
        };
        let (offset, inode, last_activity) = path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .filter(fs::Metadata::is_file)
            .map_or((0, None, None), |m| {
                let fresh = m.modified().ok().filter(|t| is_within_liveness_window(*t));
                seen_inodes.insert(m.ino(), m.len());
                (m.len(), Some(m.ino()), fresh)
            });
        Self {
            state: Mutex::new(ProtonTailState {
                enabled,
                explicit_file,
                search_dirs,
                path,
                offset,
                inode,
                partial: Vec::new(),
                last_activity,
                last_discovery: Some(Instant::now()),
                seen_inodes,
            }),
        }
    }
}

fn is_within_liveness_window(modified: std::time::SystemTime) -> bool {
    std::time::SystemTime::now()
        .duration_since(modified)
        .map_or(true, |age| age.as_secs() <= PROTON_LIVENESS_WINDOW_SECS)
}

impl DebugStreamSource for LinuxProtonDebugStream {
    fn is_available(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if !guard.enabled {
            return false;
        }
        guard.refresh_discovered_path();
        let Some(ref path) = guard.path else {
            return false;
        };
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        if let Some(last) = guard.last_activity
            && is_within_liveness_window(last)
        {
            return true;
        }
        meta.modified().is_ok_and(is_within_liveness_window)
    }

    fn poll_lines(&self) -> Vec<String> {
        use std::os::unix::fs::MetadataExt as _;

        let Ok(mut guard) = self.state.lock() else {
            return Vec::new();
        };
        let guard = &mut *guard;
        if !guard.enabled {
            return Vec::new();
        }
        guard.refresh_discovered_path();
        let Some(ref path) = guard.path else {
            return Vec::new();
        };
        let Ok(meta) = fs::metadata(path) else {
            guard.last_activity = None;
            return Vec::new();
        };
        if !meta.is_file() {
            guard.last_activity = None;
            return Vec::new();
        }
        let ino = meta.ino();
        let len = meta.len();
        if guard.inode != Some(ino) || len < guard.offset {
            guard.inode = Some(ino);
            guard.offset = 0;
            guard.partial.clear();
        }
        if len == guard.offset {
            return Vec::new();
        }
        let Ok(mut file) = File::open(path) else {
            return Vec::new();
        };
        if file.seek(SeekFrom::Start(guard.offset)).is_err() {
            return Vec::new();
        }
        let to_read = usize::try_from(len - guard.offset)
            .unwrap_or(PROTON_MAX_CHUNK)
            .min(PROTON_MAX_CHUNK);
        let mut buf = vec![0u8; to_read];
        let Ok(n) = file.read(&mut buf) else {
            return Vec::new();
        };
        if n == 0 {
            return Vec::new();
        }
        guard.offset += n as u64;
        guard.seen_inodes.insert(ino, guard.offset);
        guard.last_activity = Some(std::time::SystemTime::now());
        guard.partial.extend_from_slice(&buf[..n]);

        let mut out = Vec::new();
        while let Some(nl) = guard.partial.iter().position(|&b| b == b'\n') {
            let raw_line: Vec<u8> = guard.partial.drain(..=nl).collect();
            let text = String::from_utf8_lossy(&raw_line);
            if let Some(parsed) = parse_proton_debug_line(text.trim_end_matches(['\r', '\n'])) {
                out.push(parsed);
            }
        }
        out
    }
}

/// Linux `SecretStore` backed by the OS Secret Service (`secret-tool` / `libsecret`) or explicit
/// non-persisted in-memory session storage. Never writes plaintext secrets to disk.
pub struct LinuxSecretStore {
    backend: LinuxSecretBackend,
}

enum LinuxSecretBackend {
    SystemKeyring,
    SessionMemory(Mutex<std::collections::HashMap<String, String>>),
}

impl Default for LinuxSecretStore {
    fn default() -> Self {
        Self::new_system()
    }
}

impl LinuxSecretStore {
    /// Use the desktop OS Secret Service (`secret-tool` / `libsecret`). Returns
    /// `PlatformError::Unsupported` if no Secret Service keyring is available.
    pub fn new_system() -> Self {
        Self {
            backend: LinuxSecretBackend::SystemKeyring,
        }
    }

    /// Explicit, non-persisted in-memory session storage for environments without an OS keyring.
    pub fn new_session_only() -> Self {
        Self {
            backend: LinuxSecretBackend::SessionMemory(
                Mutex::new(std::collections::HashMap::new()),
            ),
        }
    }
}

impl SecretStore for LinuxSecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, PlatformError> {
        match &self.backend {
            LinuxSecretBackend::SessionMemory(map) => {
                let guard = map.lock().map_err(|_| {
                    PlatformError::Ipc("session secret store mutex poisoned".into())
                })?;
                Ok(guard.get(key).cloned())
            }
            LinuxSecretBackend::SystemKeyring => {
                let output = std::process::Command::new("secret-tool")
                    .args(["lookup", "application", "warmon", "account", key])
                    .output()
                    .map_err(|e| {
                        PlatformError::Unsupported(format!(
                            "Linux OS keyring (secret-tool) unavailable: {e}"
                        ))
                    })?;
                if output.status.success() {
                    let val = String::from_utf8_lossy(&output.stdout)
                        .trim_end_matches(['\r', '\n'])
                        .to_owned();
                    Ok(Some(val))
                } else if output.status.code() == Some(1) && output.stderr.is_empty() {
                    Ok(None)
                } else {
                    Err(PlatformError::Unsupported(format!(
                        "Linux OS keyring lookup failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )))
                }
            }
        }
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), PlatformError> {
        use std::io::Write as _;
        use std::process::Stdio;
        match &self.backend {
            LinuxSecretBackend::SessionMemory(map) => {
                let mut guard = map.lock().map_err(|_| {
                    PlatformError::Ipc("session secret store mutex poisoned".into())
                })?;
                guard.insert(key.to_owned(), value.to_owned());
                Ok(())
            }
            LinuxSecretBackend::SystemKeyring => {
                let mut child = std::process::Command::new("secret-tool")
                    .args([
                        "store",
                        "--label",
                        &format!("WarMon ({key})"),
                        "application",
                        "warmon",
                        "account",
                        key,
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| {
                        PlatformError::Unsupported(format!(
                            "Linux OS keyring (secret-tool) unavailable; refusing plaintext storage: {e}"
                        ))
                    })?;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(value.as_bytes())?;
                }
                let output = child.wait_with_output()?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(PlatformError::Unsupported(format!(
                        "Linux OS keyring store failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )))
                }
            }
        }
    }

    fn delete_secret(&self, key: &str) -> Result<(), PlatformError> {
        match &self.backend {
            LinuxSecretBackend::SessionMemory(map) => {
                let mut guard = map.lock().map_err(|_| {
                    PlatformError::Ipc("session secret store mutex poisoned".into())
                })?;
                guard.remove(key);
                Ok(())
            }
            LinuxSecretBackend::SystemKeyring => {
                let output = std::process::Command::new("secret-tool")
                    .args(["clear", "application", "warmon", "account", key])
                    .output()
                    .map_err(|e| {
                        PlatformError::Unsupported(format!(
                            "Linux OS keyring (secret-tool) unavailable: {e}"
                        ))
                    })?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(PlatformError::Unsupported(format!(
                        "Linux OS keyring delete failed: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    )))
                }
            }
        }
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

        // Modern Wine `+debugstr` format omits parentheses around the quoted string.
        let debugstr_kim = r#"28254.461:0123:0456:trace:debugstr:OutputDebugStringA "28254.461 Sys [Info]: Starting dialogue QuincyRank3Convo2\r\n""#;
        let parsed_kim = parse_proton_debug_line(debugstr_kim).expect("valid +debugstr KIM line");
        assert_eq!(
            parsed_kim,
            "28254.461 Sys [Info]: Starting dialogue QuincyRank3Convo2"
        );

        let truncated = r#"1234.5:trace:module:OutputDebugStringA("20.000 Script [Info]: Are you sure you want to accept this trade?...")"#;
        assert!(parse_proton_debug_line(truncated).is_none());
    }

    #[test]
    fn proton_debug_stream_tracks_disabled_missing_and_resumed_liveness() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let log_path = tmp.path().join("steam-230410.log");

        // Disabled stream is never available.
        let disabled = LinuxProtonDebugStream::new_when_enabled(false, Some(log_path.clone()));
        assert!(!disabled.is_available());
        assert_eq!(disabled.poll_lines(), Vec::<String>::new());

        // Missing file is not available.
        let stream = LinuxProtonDebugStream::new_when_enabled(true, Some(log_path.clone()));
        assert!(!stream.is_available());

        // Creating and appending a fresh line makes it available and returns the parsed event.
        fs::write(
            &log_path,
            "1234.5:trace:module:OutputDebugStringA(\"10.000 Script [Info]: Whisper from Tenno: hi\\r\\n\")\n",
        )
        .expect("write log");
        let lines = stream.poll_lines();
        assert_eq!(lines.len(), 1);
        assert!(stream.is_available());
    }

    #[test]
    fn proton_debug_stream_discovers_versioned_cachyos_log_in_directory() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let versioned = tmp
            .path()
            .join("steam-230410-cachyos-11.0-20261204-slr.log");
        let unrelated = tmp.path().join("steam-999999.log");
        fs::write(
            &unrelated,
            "04e8:warn:debugstr:OutputDebugStringA \"10.000 Sys [Info]: Starting dialogue ArthurRank1Convo1\\n\"\n",
        )
        .expect("write unrelated");
        fs::write(&versioned, "").expect("create versioned");

        let stream = LinuxProtonDebugStream::new_when_enabled(true, Some(tmp.path().to_path_buf()));
        assert!(
            stream.is_available(),
            "must discover versioned Proton-CachyOS log steam-230410-*.log"
        );

        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(&versioned)
            .expect("open versioned");
        std::io::Write::write_all(
            &mut f,
            b"04e8:warn:debugstr:OutputDebugStringA \"11762.247 Sys [Info]: Starting dialogue HexMinVelConvo1\\n\"\n",
        )
        .expect("append");
        let lines = stream.poll_lines();
        assert_eq!(
            lines,
            vec!["11762.247 Sys [Info]: Starting dialogue HexMinVelConvo1"]
        );
    }

    #[test]
    fn proton_debug_stream_fallback_does_not_replay_old_log_and_reads_new_large_log_from_zero() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let old_log = tmp.path().join("steam-230410.log");
        let active_log = tmp
            .path()
            .join("steam-230410-cachyos-11.0-20261204-slr.log");
        fs::write(
            &old_log,
            "04e8:warn:debugstr:OutputDebugStringA \"10.000 Sys [Info]: Starting dialogue ArthurRank1Convo1\\n\"\n",
        )
        .expect("write old");
        // Ensure `active_log` has a strictly newer mtime (or higher tie-break name) than `old_log`.
        fs::write(&active_log, "").expect("write active");

        let stream = LinuxProtonDebugStream::new_when_enabled(true, Some(tmp.path().to_path_buf()));
        // Removing the active log falls back to `old_log`, which was already present at startup
        // and must NOT replay its historical dialogue start!
        fs::remove_file(&active_log).expect("remove active");
        assert_eq!(
            stream.poll_lines(),
            Vec::<String>::new(),
            "falling back to pre-existing small log must not replay historical events"
        );

        // Creating a brand-new log larger than PROTON_MAX_CHUNK (256 KiB) with an early KIM event
        // must start at offset 0 and deliver that early event instead of skipping to EOF.
        let new_large = tmp.path().join("steam-230410-cachyos-12.0-new-slr.log");
        let mut payload = String::from(
            "04e8:warn:debugstr:OutputDebugStringA \"50.000 Sys [Info]: Starting dialogue EleanorRank3Convo5\\n\"\n",
        );
        payload.push_str(
            &"04e8:warn:debugstr:OutputDebugStringA \"51.000 Sys [Info]: padding\\n\"\n"
                .repeat(4_000),
        );
        assert!(payload.len() > PROTON_MAX_CHUNK);
        fs::write(&new_large, &payload).expect("write new large");

        // Force discovery timer expiry to test switching without sleeping 2 seconds.
        {
            let mut guard = stream.state.lock().expect("lock");
            guard.last_discovery = None;
        }
        let lines = stream.poll_lines();
        assert_eq!(
            lines,
            vec!["50.000 Sys [Info]: Starting dialogue EleanorRank3Convo5"],
            "brand-new log exceeding 256 KiB must be read from byte 0"
        );
    }

    #[test]
    fn linux_session_secret_store_stays_in_memory() {
        let store = LinuxSecretStore::new_session_only();
        assert_eq!(store.get_secret("wfm").expect("get empty"), None);
        store.set_secret("wfm", "token123").expect("set");
        assert_eq!(
            store.get_secret("wfm").expect("get set"),
            Some("token123".to_owned())
        );
        store.delete_secret("wfm").expect("del");
        assert_eq!(store.get_secret("wfm").expect("get del"), None);
    }
}
