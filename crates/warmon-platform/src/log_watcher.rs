//! Authoritative `EE.log` bootstrap + EOF tailer preserving bare `\r` for trade dialogs.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use warmon_domain::{
    BootstrapContext, BootstrapKimSession, parse_bootstrap_kim_session, parse_ee_cfg_ui_scale,
};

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

/// Read the last `MAX_BOOTSTRAP_BYTES` of `ee_log` (complete lines only) to recover an active
/// KIM dialogue without modifying an attached [`FileLogWatcher`]'s cursor.
pub fn read_bootstrap_kim_from_tail(ee_log: &Path) -> Option<BootstrapKimSession> {
    let mut file = File::open(ee_log).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(MAX_BOOTSTRAP_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.take(len - start).read_to_end(&mut buf).ok()?;
    let (complete_slice, _) = split_complete_lines(&buf, start > 0);
    let text = String::from_utf8_lossy(complete_slice);
    parse_bootstrap_kim_session(&text)
}

fn split_complete_lines(buf: &[u8], skip_leading_fragment: bool) -> (&[u8], &[u8]) {
    let (mut complete, trailing) = match buf.iter().rposition(|&b| b == b'\n') {
        Some(last_nl) => (&buf[..=last_nl], &buf[last_nl + 1..]),
        None => (&[][..], buf),
    };
    if skip_leading_fragment {
        complete = match complete.iter().position(|&b| b == b'\n') {
            Some(first_nl) => &complete[first_nl + 1..],
            None => &[][..],
        };
    }
    (complete, trailing)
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
        // Bound the read to the captured length so concurrent appends cannot be read twice,
        // and carry any incomplete trailing line into `guard.partial`.
        let mut buf = Vec::new();
        file.take(len - start).read_to_end(&mut buf)?;
        let end_offset = start.saturating_add(buf.len() as u64);

        let (complete_slice, trailing_partial) = split_complete_lines(&buf, start > 0);
        let text = String::from_utf8_lossy(complete_slice);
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
        }
        ctx.active_kim = parse_bootstrap_kim_session(&text);

        let mut guard = self
            .state
            .lock()
            .map_err(|_| PlatformError::Ipc("log watcher lock poisoned".into()))?;
        guard.path = Some(ee_log.to_path_buf());
        guard.offset = end_offset;
        guard.partial = trailing_partial.to_vec();
        Ok(ctx)
    }

    fn poll_new_lines(&self) -> Result<(Vec<String>, bool), PlatformError> {
        let guard = &mut *self
            .state
            .lock()
            .map_err(|_| PlatformError::Ipc("log watcher lock poisoned".into()))?;
        let Some(ref path) = guard.path else {
            return Ok((Vec::new(), false));
        };

        let meta = fs::metadata(path)?;
        let len = meta.len();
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

        let mut file = File::open(path)?;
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

    #[test]
    fn bootstrap_retains_incomplete_trailing_line_for_next_poll() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let ee_log = tmp.path().join("EE.log");
        // Final line is incomplete (no `\n` yet) when bootstrap attaches.
        fs::write(
            &ee_log,
            "1.000 Sys [Info]: Logging in as Tenno\r\n10.000 Sys [Info]: Starting dial",
        )
        .expect("write");

        let watcher = FileLogWatcher::new();
        let ctx = watcher.bootstrap_and_seek_eof(&ee_log).expect("bootstrap");
        assert!(ctx.logged_in);
        assert!(
            ctx.active_kim.is_none(),
            "incomplete line must not be parsed during bootstrap"
        );

        // Next write completes the split line and appends a second line.
        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(&ee_log)
            .expect("open");
        f.write_all(b"ogue ArthurRank3Convo3\r\n11.000 Sys [Info]: WM_ACTIVATEAPP 1\r\n")
            .expect("append");
        let (lines, trunc) = watcher.poll_new_lines().expect("poll");
        assert!(!trunc);
        assert_eq!(
            lines,
            vec![
                "10.000 Sys [Info]: Starting dialogue ArthurRank3Convo3",
                "11.000 Sys [Info]: WM_ACTIVATEAPP 1",
            ]
        );
    }
}
