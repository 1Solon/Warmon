//! Profile-scoped single-instance lock and local IPC for `focus` and `warmon trigger <action>`.
//!
//! - Windows: named pipe `\\.\pipe\warmon-<hash>`
//! - Linux: Unix domain socket `$XDG_RUNTIME_DIR/warmon-<hash>.sock` (or temp dir fallback)

use std::path::Path;
#[cfg(not(windows))]
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use warmon_domain::TriggerAction;

use crate::PlatformError;

/// Messages exchanged over the profile-scoped local IPC channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCommand {
    Focus,
    Trigger(TriggerAction),
}

impl IpcCommand {
    pub fn encode(&self) -> String {
        match self {
            Self::Focus => "focus\n".to_owned(),
            Self::Trigger(action) => format!("trigger:{}\n", action.as_cli_str()),
        }
    }

    pub fn decode(line: &str) -> Result<Self, PlatformError> {
        let trimmed = line.trim();
        if trimmed == "focus" {
            return Ok(Self::Focus);
        }
        if let Some(rest) = trimmed.strip_prefix("trigger:") {
            let action =
                TriggerAction::parse_cli(rest).map_err(|e| PlatformError::Ipc(e.to_string()))?;
            return Ok(Self::Trigger(action));
        }
        Err(PlatformError::Ipc(format!(
            "unknown ipc command: {trimmed}"
        )))
    }
}

/// Deterministic 16-hex profile hash derived from the canonicalized `<data_dir>`.
pub fn profile_hash(data_dir: &Path) -> String {
    let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    #[cfg(windows)]
    let normalized = canonical.to_string_lossy().to_ascii_lowercase();
    #[cfg(not(windows))]
    let normalized = canonical.to_string_lossy().into_owned();
    let digest = Sha256::digest(normalized.as_bytes());
    hex::encode(&digest[..8])
}

/// Compute the platform-specific endpoint string for `<data_dir>`.
pub fn ipc_endpoint(data_dir: &Path) -> String {
    let hash = profile_hash(data_dir);
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\warmon-{hash}")
    }
    #[cfg(not(windows))]
    {
        linux_socket_path(&hash).to_string_lossy().to_string()
    }
}

#[cfg(not(windows))]
fn linux_socket_path(hash: &str) -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    base.join(format!("warmon-{hash}.sock"))
}

/// Outcome of attempting to acquire the single-instance lock for a data directory.
pub enum SingleInstanceAcquisition {
    /// This process is the primary instance for `<data_dir>`.
    Primary {
        guard: IpcServerGuard,
        rx: mpsc::UnboundedReceiver<IpcCommand>,
    },
    /// Another instance is already running and has been notified to focus.
    SecondaryFocused,
}

/// Keeps the IPC listener task alive; dropping it stops the listener and cleans up socket files.
pub struct IpcServerGuard {
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
    #[cfg(not(windows))]
    socket_path: PathBuf,
}

impl Drop for IpcServerGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        #[cfg(not(windows))]
        {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }
}

/// Send an `IpcCommand` synchronously to an already-running instance for `<data_dir>`.
pub fn send_command_sync(data_dir: &Path, command: &IpcCommand) -> Result<(), PlatformError> {
    let payload = command.encode();
    #[cfg(windows)]
    {
        use std::io::Write as _;
        let pipe_name = ipc_endpoint(data_dir);
        let mut pipe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe_name)?;
        pipe.write_all(payload.as_bytes())?;
        pipe.flush()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        use std::io::Write as _;
        use std::os::unix::net::UnixStream;
        let path = linux_socket_path(&profile_hash(data_dir));
        let mut stream = UnixStream::connect(&path)?;
        stream.write_all(payload.as_bytes())?;
        stream.flush()?;
        Ok(())
    }
}

/// Acquire the profile-scoped single-instance IPC endpoint on a Tokio runtime handle.
///
/// If another WarMon instance already owns `<data_dir>`, sends `IpcCommand::Focus` to it
/// and returns `SingleInstanceAcquisition::SecondaryFocused`.
pub fn acquire_single_instance(
    data_dir: &Path,
    rt: &tokio::runtime::Handle,
) -> Result<SingleInstanceAcquisition, PlatformError> {
    #[cfg(windows)]
    {
        acquire_windows(data_dir, rt)
    }
    #[cfg(not(windows))]
    {
        acquire_unix(data_dir, rt)
    }
}

#[cfg(windows)]
fn acquire_windows(
    data_dir: &Path,
    rt: &tokio::runtime::Handle,
) -> Result<SingleInstanceAcquisition, PlatformError> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::windows::named_pipe::ServerOptions;

    let pipe_name = ipc_endpoint(data_dir);
    let first_server = {
        let _enter = rt.enter();
        ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_name)
    };

    let mut server = match first_server {
        Ok(s) => s,
        Err(err) if err.raw_os_error() == Some(5) || err.raw_os_error() == Some(231) => {
            // Another instance holds the first pipe instance; focus it.
            let _ = send_command_sync(data_dir, &IpcCommand::Focus);
            return Ok(SingleInstanceAcquisition::SecondaryFocused);
        }
        Err(err) => return Err(PlatformError::Io(err)),
    };

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();

    rt.spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                res = server.connect() => {
                    if res.is_err() {
                        break;
                    }
                    let connected = server;
                    // Create the next pipe instance immediately so concurrent clients aren't dropped.
                    server = match ServerOptions::new().create(&pipe_name) {
                        Ok(next) => next,
                        Err(_) => break,
                    };
                    let tx = cmd_tx.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(connected);
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.is_ok()
                            && let Ok(cmd) = IpcCommand::decode(&line)
                        {
                            let _ = tx.send(cmd);
                        }
                    });
                }
            }
        }
    });

    Ok(SingleInstanceAcquisition::Primary {
        guard: IpcServerGuard {
            shutdown_tx: Some(shutdown_tx),
        },
        rx: cmd_rx,
    })
}

#[cfg(not(windows))]
fn acquire_unix(
    data_dir: &Path,
    rt: &tokio::runtime::Handle,
) -> Result<SingleInstanceAcquisition, PlatformError> {
    use std::os::unix::net::UnixStream;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::UnixListener;

    let socket_path = linux_socket_path(&profile_hash(data_dir));

    if socket_path.exists() {
        if UnixStream::connect(&socket_path).is_ok() {
            let _ = send_command_sync(data_dir, &IpcCommand::Focus);
            return Ok(SingleInstanceAcquisition::SecondaryFocused);
        }
        // Stale socket from a crashed instance.
        let _ = std::fs::remove_file(&socket_path);
    }

    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(&socket_path)?
    };

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();

    rt.spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                res = listener.accept() => {
                    let Ok((stream, _)) = res else {
                        break;
                    };
                    let tx = cmd_tx.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.is_ok()
                            && let Ok(cmd) = IpcCommand::decode(&line)
                        {
                            let _ = tx.send(cmd);
                        }
                    });
                }
            }
        }
    });

    Ok(SingleInstanceAcquisition::Primary {
        guard: IpcServerGuard {
            shutdown_tx: Some(shutdown_tx),
            socket_path,
        },
        rx: cmd_rx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_command_round_trip() {
        assert_eq!(
            IpcCommand::decode(&IpcCommand::Focus.encode()).expect("decode focus"),
            IpcCommand::Focus
        );
        let trig = IpcCommand::Trigger(TriggerAction::ScanRelicRewards);
        assert_eq!(
            IpcCommand::decode(&trig.encode()).expect("decode trigger"),
            trig
        );
    }

    #[tokio::test]
    async fn single_instance_scopes_by_data_dir_and_delivers_triggers() {
        let dir_a = tempfile::tempdir().expect("dir_a");
        let dir_b = tempfile::tempdir().expect("dir_b");
        let handle = tokio::runtime::Handle::current();

        let primary_a = acquire_single_instance(dir_a.path(), &handle).expect("primary_a");
        let (guard_a, mut rx_a) = match primary_a {
            SingleInstanceAcquisition::Primary { guard, rx } => (guard, rx),
            SingleInstanceAcquisition::SecondaryFocused => panic!("expected primary"),
        };

        // Different data-dir runs concurrently without lock collision.
        let primary_b = acquire_single_instance(dir_b.path(), &handle).expect("primary_b");
        let _guard_b = match primary_b {
            SingleInstanceAcquisition::Primary { guard, .. } => guard,
            SingleInstanceAcquisition::SecondaryFocused => panic!("expected concurrent primary"),
        };

        // Second launch for dir_a focuses primary_a.
        let second_a = acquire_single_instance(dir_a.path(), &handle).expect("second_a");
        assert!(matches!(
            second_a,
            SingleInstanceAcquisition::SecondaryFocused
        ));

        let received = tokio::time::timeout(std::time::Duration::from_secs(2), rx_a.recv())
            .await
            .expect("focus timeout")
            .expect("focus cmd");
        assert_eq!(received, IpcCommand::Focus);

        // `warmon trigger` delivers TriggerAction over the same endpoint.
        send_command_sync(dir_a.path(), &IpcCommand::Trigger(TriggerAction::ScanRiven))
            .expect("send trigger");
        let trig = tokio::time::timeout(std::time::Duration::from_secs(2), rx_a.recv())
            .await
            .expect("trigger timeout")
            .expect("trigger cmd");
        assert_eq!(trig, IpcCommand::Trigger(TriggerAction::ScanRiven));

        drop(guard_a);
    }
}
