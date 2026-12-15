//! Privacy-scrubbed rolling file logging tee into `<data_dir>/logs/app/warmon.log`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use warmon_domain::PrivacyScrubber;

const LOG_FILE_NAME: &str = "warmon.log";
const DEFAULT_MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ROTATED_FILES: usize = 2;

struct RotatingState {
    path: PathBuf,
    max_bytes: u64,
    current_bytes: u64,
    file: Option<File>,
    scrubber: PrivacyScrubber,
}

impl RotatingState {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let current_bytes = file.metadata().map_or(0, |m| m.len());
        Ok(Self {
            path,
            max_bytes: max_bytes.max(1),
            current_bytes,
            file: Some(file),
            scrubber: PrivacyScrubber::default(),
        })
    }

    fn rotate_if_needed(&mut self, incoming: usize) -> io::Result<()> {
        if self.current_bytes.saturating_add(incoming as u64) <= self.max_bytes {
            return Ok(());
        }
        // Drop the open handle before renaming so Windows does not reject rename with sharing error.
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        for idx in (1..=MAX_ROTATED_FILES).rev() {
            let dst = rotated_path(&self.path, idx);
            if idx == MAX_ROTATED_FILES {
                let _ = fs::remove_file(&dst);
            }
            let src = if idx == 1 {
                self.path.clone()
            } else {
                rotated_path(&self.path, idx - 1)
            };
            if src.exists() {
                let _ = fs::rename(&src, &dst);
            }
        }
        self.file = Some(
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?,
        );
        self.current_bytes = 0;
        Ok(())
    }

    fn write_scrubbed(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        let scrubbed = self.scrubber.scrub(&text);
        let bytes = scrubbed.as_bytes();
        self.rotate_if_needed(bytes.len())?;
        if let Some(ref mut f) = self.file {
            f.write_all(bytes)?;
            self.current_bytes = self.current_bytes.saturating_add(bytes.len() as u64);
        }
        Ok(buf.len())
    }
}

fn rotated_path(base: &Path, index: usize) -> PathBuf {
    let mut os = base.as_os_str().to_os_string();
    os.push(format!(".{index}"));
    PathBuf::from(os)
}

#[derive(Clone)]
struct RotatingLogMakeWriter {
    state: Arc<Mutex<RotatingState>>,
}

impl RotatingLogMakeWriter {
    fn open(dir: &Path, max_bytes: u64) -> io::Result<Self> {
        let state = RotatingState::open(dir.join(LOG_FILE_NAME), max_bytes)?;
        Ok(Self {
            state: Arc::new(Mutex::new(state)),
        })
    }
}

struct RotatingLogWriter {
    state: Arc<Mutex<RotatingState>>,
}

impl Write for RotatingLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Ok(mut guard) = self.state.lock() else {
            return Ok(buf.len());
        };
        guard.write_scrubbed(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut guard) = self.state.lock()
            && let Some(ref mut f) = guard.file
        {
            let _ = f.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RotatingLogMakeWriter {
    type Writer = RotatingLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingLogWriter {
            state: Arc::clone(&self.state),
        }
    }
}

/// Initialize global `tracing` subscriber teeing stdout and `<data_dir>/logs/app/warmon.log`
/// (with privacy scrubbing and bounded size rotation so Windows GUI builds still leave logs).
pub fn init(data_dir: &Path) {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let log_dir = data_dir.join("logs").join("app");

    if let Ok(file_writer) = RotatingLogMakeWriter::open(&log_dir, DEFAULT_MAX_LOG_BYTES) {
        let _ = tracing_subscriber::registry()
            .with(env_filter)
            .with(tracing_subscriber::fmt::layer())
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(file_writer),
            )
            .try_init();
    } else {
        let _ = tracing_subscriber::registry()
            .with(env_filter)
            .with(tracing_subscriber::fmt::layer())
            .try_init();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotating_log_writer_scrubs_secrets_and_rotates_past_cap() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let make = RotatingLogMakeWriter::open(tmp.path(), 64).expect("open");

        {
            let mut w = make.make_writer();
            writeln!(w, "sync accountId=507f1f77bcf86cd799439011 nonce=999888777").expect("w1");
            w.flush().expect("flush");
        }
        {
            let mut w = make.make_writer();
            writeln!(
                w,
                "second event line long enough to trigger log file rotation cleanly"
            )
            .expect("w2");
            w.flush().expect("flush");
        }

        let current = fs::read_to_string(tmp.path().join(LOG_FILE_NAME)).expect("read current");
        let rotated = fs::read_to_string(tmp.path().join("warmon.log.1")).expect("read rotated");
        assert!(current.contains("second event line"));
        assert!(!rotated.contains("507f1f77bcf86cd799439011"));
        assert!(!rotated.contains("999888777"));
    }
}
