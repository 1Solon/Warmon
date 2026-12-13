//! Authoritative `EE.log` bootstrap + EOF tailer preserving bare `\r` for trade dialogs.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use warmon_domain::{BootstrapContext, parse_ee_cfg_ui_scale};

use crate::PlatformError;
use crate::traits::LogFileWatcher;

const MAX_BOOTSTRAP_BYTES: u64 = 4 * 1024 * 1024;
const MAX_POLL_CHUNK_BYTES: usize = 512 * 1024;

#[derive(Debug, Default)]
struct WatcherState {
    path: Option<PathBuf>,
    offset: u64,
    partial: Vec<u8>,
}

/// Cross-platform `EE.log` file watcher with startup metadata bootstrap, EOF seek, truncation
/// detection, and bare-`\r` preservation inside lines.
#[derive(Debug, Default)]
pub struct FileLogWatcher {
    state: Mutex<WatcherState>,
}

impl FileLogWatcher {
    pub fn new() -> Self {
        Self::default()
    }
}

impl LogFileWatcher for FileLogWatcher {
    fn bootstrap_and_seek_eof(&self, ee_log: &Path) -> Result<BootstrapContext, PlatformError> {
        let mut ctx = BootstrapContext::default();

        // Read `EE.cfg` sibling for `Flash.FlashDrawScale`.
        if let Some(cfg_path) = ee_log.parent().map(|p| p.join("EE.cfg"))
            && let Ok(cfg_text) = fs::read_to_string(&cfg_path)
        {
            ctx.ui_scale = parse_ee_cfg_ui_scale(&cfg_text);
        }

        let mut file = File::open(ee_log)?;
        let len = file.metadata()?.len();
        let start = len.saturating_sub(MAX_BOOTSTRAP_BYTES);
        file.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;

        let text = String::from_utf8_lossy(&buf);
        for line in text.split('\n') {
            if line.contains("Logging in as ") || line.contains("MainMenu::LoginDone") {
                ctx.logged_in = true;
            }
            if let Some(pos) = line.find("activeMissionTag=") {
                ctx.active_fissure_tag = line[pos + "activeMissionTag=".len()..]
                    .split_whitespace()
                    .next()
                    .map(|s| {
                        s.trim_matches(|c| c == ',' || c == '"' || c == ';')
                            .to_owned()
                    });
            }
            if line.contains("ArbitrationStart:") && !line.contains("client=true") {
                ctx.active_arbi_node = line
                    .split("ArbitrationStart:")
                    .nth(1)
                    .and_then(|s| s.split_whitespace().next())
                    .map(ToOwned::to_owned);
            } else if line.contains("EndOfMatch") || line.contains("ArbitrationEnd") {
                ctx.active_arbi_node = None;
            }
        }

        let mut guard = self
            .state
            .lock()
            .map_err(|_| PlatformError::Ipc("log watcher lock poisoned".into()))?;
        guard.path = Some(ee_log.to_path_buf());
        guard.offset = len;
        guard.partial.clear();
        Ok(ctx)
    }

    fn poll_new_lines(&self) -> Result<(Vec<String>, bool), PlatformError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| PlatformError::Ipc("log watcher lock poisoned".into()))?;
        let Some(ref path) = guard.path else {
            return Ok((Vec::new(), false));
        };

        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut truncated = false;
        if len < guard.offset {
            // Game restarted and truncated `EE.log`.
            guard.offset = 0;
            guard.partial.clear();
            truncated = true;
        }
        if len == guard.offset {
            return Ok((Vec::new(), truncated));
        }

        file.seek(SeekFrom::Start(guard.offset))?;
        let to_read = usize::try_from(len - guard.offset)
            .unwrap_or(MAX_POLL_CHUNK_BYTES)
            .min(MAX_POLL_CHUNK_BYTES);
        let mut chunk = vec![0u8; to_read];
        let n = file.read(&mut chunk)?;
        chunk.truncate(n);
        guard.offset += n as u64;

        guard.partial.extend_from_slice(&chunk);

        // Split strictly on `\n` so bare `\r` inside Warframe trade confirmation dialogs stays intact!
        let mut lines = Vec::new();
        while let Some(nl_pos) = guard.partial.iter().position(|&b| b == b'\n') {
            let mut raw_line = guard.partial.drain(..=nl_pos).collect::<Vec<u8>>();
            // Pop only the trailing `\n` (and trailing `\r` right before `\n`, keeping internal `\r`!).
            if raw_line.last() == Some(&b'\n') {
                raw_line.pop();
            }
            if raw_line.last() == Some(&b'\r') {
                raw_line.pop();
            }
            lines.push(String::from_utf8_lossy(&raw_line).into_owned());
        }

        Ok((lines, truncated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn bootstrap_seeks_to_eof_and_preserves_bare_cr_trade_lines() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ee_log = tmp.path().join("EE.log");
        let ee_cfg = tmp.path().join("EE.cfg");
        fs::write(
            &ee_cfg,
            "FlashDrawScaleMode=DSM_CUSTOM\nFlashDrawScale=0.80\n",
        )
        .expect("cfg");
        fs::write(
            &ee_log,
            "1.000 Sys [Info]: Logging in as Tenno\n2.000 Sys [Info]: activeMissionTag=VoidT3\n",
        )
        .expect("log");

        let watcher = FileLogWatcher::new();
        let ctx = watcher.bootstrap_and_seek_eof(&ee_log).expect("bootstrap");
        assert!(ctx.logged_in);
        assert_eq!(ctx.active_fissure_tag.as_deref(), Some("VoidT3"));
        assert_eq!(ctx.ui_scale, Some(0.80));

        // EOF seek means zero stale lines on first poll.
        let (initial_lines, trunc) = watcher.poll_new_lines().expect("poll 1");
        assert_eq!(initial_lines.len(), 0);
        assert!(!trunc);

        // Append a line with bare `\r` separators (trade dialog).
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(&ee_log)
            .expect("open");
        f.write_all(b"5.000 Script: You will receive:\r50 Platinum\r\n")
            .expect("write");
        let (new_lines, _) = watcher.poll_new_lines().expect("poll 2");
        assert_eq!(
            new_lines,
            vec!["5.000 Script: You will receive:\r50 Platinum"]
        );
    }
}
