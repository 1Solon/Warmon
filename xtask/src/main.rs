//! WarMon developer & CI automation (`cargo xtask <command>`).

mod assets;
mod canary;
mod check;
mod dev;
mod screenshot;
mod seed;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "xtask", about = "WarMon workspace automation tasks")]
struct XtaskCli {
    #[command(subcommand)]
    command: XtaskCommand,
}

#[derive(Debug, Subcommand)]
enum XtaskCommand {
    /// Run fmt, clippy (headless), check-deps, cargo deny, and cargo test-headless.
    Check,
    /// Run full local gate matching CI: fmt, check-deps, workspace + UI clippy, and headless + UI tests.
    CheckAll,
    /// Verify the 7-crate dependency DAG, zero gpui leakage, and audited unsafe submodules.
    CheckDeps,
    /// Download and SHA-256 verify Apache-2.0 ONNX models and CPU ORT dylibs into `.cache/ocr-assets/`.
    FetchOcrAssets,
    /// Build `.cache/seed/seed-baseline.zst` with sanity floors and SHA-256 manifest.
    BuildSeed {
        /// Build offline from the minimal synthetic seed fixture instead of fetching upstream.
        #[arg(long)]
        synthetic: bool,
    },
    /// Run `fetch-ocr-assets` and `build-seed` and verify staged asset manifest.
    StageAssets {
        /// Fail hard if any staged asset is missing or fails SHA-256 verification.
        #[arg(long)]
        verify_only: bool,
        /// Use the offline synthetic seed fixture when building `seed-baseline.zst`.
        #[arg(long)]
        synthetic: bool,
    },
    /// Run the real-ORT (+ Windows WinRT) golden OCR accuracy & latency suite.
    TestOcr,
    /// Probe live read-only upstream endpoints for schema drift (non-blocking canary).
    CheckUpstreamSchemas,
    /// Capture a PNG screenshot of the live WarMon window (Windows PrintWindow / D3D11).
    Screenshot {
        /// Destination PNG path (defaults to `.cache/screenshots/warmon.png`).
        #[arg(long, default_value = ".cache/screenshots/warmon.png")]
        out: PathBuf,
        /// Route to open when combined with `--launch` (e.g. `inventory`, `foundry`).
        #[arg(long, value_name = "ROUTE")]
        route: Option<String>,
        /// Build and temporarily launch WarMon before capturing, then exit it automatically.
        #[arg(long)]
        launch: bool,
        /// Milliseconds to wait after `--launch` before capturing.
        #[arg(long, default_value_t = 2500)]
        wait_ms: u64,
        /// Optional crop region in pixels (`WxH+X+Y`, e.g. `320x64+0+0`) for close-up inspection.
        #[arg(long, value_name = "WxH+X+Y")]
        crop: Option<String>,
        /// Optional integer nearest-neighbor zoom factor (e.g. `4` for 4× pixel inspection).
        #[arg(long, default_value_t = 1)]
        zoom: u32,
    },
    /// Watch `crates/` and automatically rebuild + relaunch WarMon on file changes (`cargo dev`).
    Dev {
        /// Optional initial route to open on every relaunch (e.g. `world:dailies`, `inventory`).
        #[arg(long, value_name = "ROUTE")]
        route: Option<String>,
        /// Override the profile data directory passed to the launched WarMon instance.
        #[arg(long, value_name = "PATH")]
        data_dir: Option<PathBuf>,
        /// Launch WarMon in `--safe-mode`.
        #[arg(long)]
        safe_mode: bool,
        /// Build and run the `--release` profile instead of debug.
        #[arg(long)]
        release: bool,
    },
}

pub(crate) fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn main() -> Result<()> {
    let cli = XtaskCli::parse();
    let root = workspace_root();
    match cli.command {
        XtaskCommand::Check => check::run_check(&root),
        XtaskCommand::CheckAll => check::run_check_all(&root),
        XtaskCommand::CheckDeps => check::run_check_deps(&root),
        XtaskCommand::FetchOcrAssets => assets::fetch_ocr_assets(&root),
        XtaskCommand::BuildSeed { synthetic } => seed::build_seed(&root, synthetic),
        XtaskCommand::StageAssets {
            verify_only,
            synthetic,
        } => {
            if verify_only {
                assets::verify_ocr_assets(&root)?;
                seed::verify_seed(&root)?;
                println!("[xtask] All staged OCR and seed assets passed SHA-256 verification.");
                Ok(())
            } else {
                assets::fetch_ocr_assets(&root)?;
                seed::build_seed(&root, synthetic)?;
                assets::verify_ocr_assets(&root)?;
                seed::verify_seed(&root)?;
                println!("[xtask] Staged and verified all OCR and seed assets.");
                Ok(())
            }
        }
        XtaskCommand::TestOcr => assets::run_test_ocr(&root),
        XtaskCommand::CheckUpstreamSchemas => canary::check_upstream_schemas(),
        XtaskCommand::Screenshot {
            out,
            route,
            launch,
            wait_ms,
            crop,
            zoom,
        } => screenshot::run_screenshot(
            &root,
            &screenshot::ScreenshotOptions {
                out,
                route,
                launch,
                wait_ms,
                crop,
                zoom,
            },
        ),
        XtaskCommand::Dev {
            route,
            data_dir,
            safe_mode,
            release,
        } => dev::run_dev(
            &root,
            &dev::DevOptions {
                route,
                data_dir,
                safe_mode,
                release,
            },
        ),
    }
}
