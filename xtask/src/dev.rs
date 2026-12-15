//! Live-rebuild + auto-restart developer runner (`cargo dev` / `cargo xtask dev`).
//!
//! Launches WarMon from a copied binary (`warmon-live.exe`) so Cargo can compile and link
//! in the background without hitting Windows `.exe` file locks. If a save introduces a
//! compile error, the running window stays open while diagnostics print to the terminal;
//! as soon as a build succeeds, the old window closes cleanly and the new build launches.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use notify::{Event, EventKind, RecursiveMode, Watcher};

const DEBOUNCE_WINDOW: Duration = Duration::from_millis(300);
const WATCHED_EXTENSIONS: &[&str] = &["rs", "ftl", "sql", "toml", "svg", "png"];

pub struct DevOptions {
    pub route: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub safe_mode: bool,
    pub release: bool,
}

struct LiveChild(Option<Child>);

impl LiveChild {
    fn stop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn set(&mut self, child: Child) {
        self.stop();
        self.0 = Some(child);
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn run_dev(root: &Path, opts: &DevOptions) -> Result<()> {
    let profile_dir = if opts.release { "release" } else { "debug" };
    let exe_suffix = std::env::consts::EXE_SUFFIX;
    let built_bin = root
        .join("target")
        .join(profile_dir)
        .join(format!("warmon{exe_suffix}"));
    let live_bin = root
        .join("target")
        .join(profile_dir)
        .join(format!("warmon-live{exe_suffix}"));

    println!("[dev] Initial build of warmon ({profile_dir})...");
    let mut live = LiveChild(None);
    if build_warmon(root, opts.release)? {
        launch_live(&built_bin, &live_bin, root, opts, &mut live)?;
    } else {
        println!("[dev] Initial build failed — waiting for file changes...");
    }

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher =
        notify::recommended_watcher(tx).context("failed to initialize filesystem watcher")?;
    watcher
        .watch(&root.join("crates"), RecursiveMode::Recursive)
        .context("failed to watch crates/ directory")?;
    let root_manifest = root.join("Cargo.toml");
    if root_manifest.exists() {
        let _ = watcher.watch(&root_manifest, RecursiveMode::NonRecursive);
    }

    println!("[dev] Watching crates/ (.rs, .ftl, .sql, .toml). Press Ctrl+C to stop.");

    while let Ok(first) = rx.recv() {
        let mut trigger_path = extract_trigger_path(&first);
        if trigger_path.is_none() {
            continue;
        }

        // Coalesce multi-file saves / rustfmt bursts.
        let mut deadline = Instant::now() + DEBOUNCE_WINDOW;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Ok(ev) => {
                    if let Some(p) = extract_trigger_path(&ev) {
                        trigger_path = Some(p);
                        deadline = Instant::now() + DEBOUNCE_WINDOW;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }

        if let Some(ref changed) = trigger_path {
            let rel = changed.strip_prefix(root).unwrap_or(changed);
            println!("\n[dev] Change detected: {} — rebuilding...", rel.display());
        }

        let started = Instant::now();
        if build_warmon(root, opts.release)? {
            println!(
                "[dev] Build succeeded in {:.2}s — restarting WarMon...",
                started.elapsed().as_secs_f32()
            );
            launch_live(&built_bin, &live_bin, root, opts, &mut live)?;
        } else {
            println!("[dev] Build failed — keeping previous WarMon window open.");
        }
    }

    Ok(())
}

fn build_warmon(root: &Path, release: bool) -> Result<bool> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(root)
        .args(["build", "-p", "warmon-ui", "--bin", "warmon"]);
    if release {
        cmd.arg("--release");
    }
    let status = cmd.status().context("failed to spawn `cargo build`")?;
    Ok(status.success())
}

fn launch_live(
    built_bin: &Path,
    live_bin: &Path,
    root: &Path,
    opts: &DevOptions,
    live: &mut LiveChild,
) -> Result<()> {
    // Stop old instance first so single-instance IPC & Windows .exe handles release cleanly.
    live.stop();

    copy_with_retry(built_bin, live_bin)?;

    let mut cmd = Command::new(live_bin);
    cmd.current_dir(root);
    if let Some(ref route) = opts.route {
        cmd.args(["--route", route]);
    }
    if let Some(ref data_dir) = opts.data_dir {
        cmd.arg("--data-dir").arg(data_dir);
    }
    if opts.safe_mode {
        cmd.arg("--safe-mode");
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to launch {}", live_bin.display()))?;
    println!("[dev] Launched {} (PID {})", live_bin.display(), child.id());
    live.set(child);
    Ok(())
}

fn copy_with_retry(src: &Path, dst: &Path) -> Result<()> {
    if !src.exists() {
        bail!("expected built binary missing at {}", src.display());
    }
    let mut last_err = None;
    for attempt in 0..15 {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                thread::sleep(Duration::from_millis(80 + attempt * 20));
            }
        }
    }
    Err(last_err.map_or_else(
        || anyhow::anyhow!("failed to copy {}", src.display()),
        anyhow::Error::from,
    ))
    .with_context(|| format!("failed to stage live binary to {}", dst.display()))
}

fn extract_trigger_path(res: &notify::Result<Event>) -> Option<PathBuf> {
    let Ok(event) = res else {
        return None;
    };
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    event
        .paths
        .iter()
        .find(|p| should_trigger_rebuild(p))
        .cloned()
}

pub(crate) fn should_trigger_rebuild(path: &Path) -> bool {
    for comp in path.components() {
        if let Some(name) = comp.as_os_str().to_str()
            && matches!(name, "target" | ".git" | ".scratch" | ".cache")
        {
            return false;
        }
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| WATCHED_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_filter_matches_sources_and_ignores_target_and_temp_files() {
        assert!(should_trigger_rebuild(Path::new(
            "crates/warmon-ui/src/views/dailies.rs"
        )));
        assert!(should_trigger_rebuild(Path::new(
            "crates/warmon-ui/locales/en-US/common.ftl"
        )));
        assert!(should_trigger_rebuild(Path::new(
            "crates/warmon-storage/schema/cache.sql"
        )));
        assert!(should_trigger_rebuild(Path::new(
            "crates/warmon-ui/assets/nav/lotus_crest.svg"
        )));
        assert!(should_trigger_rebuild(Path::new(
            "crates/warmon-ui/assets/nav/inventory.png"
        )));
        assert!(!should_trigger_rebuild(Path::new(
            "target/debug/warmon.exe"
        )));
        assert!(!should_trigger_rebuild(Path::new(
            "crates/warmon-ui/src/views/dailies.rs~"
        )));
        assert!(!should_trigger_rebuild(Path::new(".scratch/notes.rs")));
    }
}
