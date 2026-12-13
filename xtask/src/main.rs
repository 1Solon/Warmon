//! WarMon developer & CI automation (`cargo xtask <command>`).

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
    },
    /// Run the real-ORT (+ Windows WinRT) golden OCR accuracy & latency suite.
    TestOcr,
    /// Probe live read-only upstream endpoints for schema drift (non-blocking canary).
    CheckUpstreamSchemas,
}

fn main() {
    let cli = XtaskCli::parse();
    match cli.command {
        XtaskCommand::Check => {
            println!("xtask check stub — completed in M0.2");
        }
        XtaskCommand::CheckDeps => {
            println!("xtask check-deps stub — completed in M0.2");
        }
        XtaskCommand::FetchOcrAssets => {
            println!("xtask fetch-ocr-assets stub — completed in M0.2");
        }
        XtaskCommand::BuildSeed { .. } => {
            println!("xtask build-seed stub — completed in M0.2");
        }
        XtaskCommand::StageAssets { .. } => {
            println!("xtask stage-assets stub — completed in M0.2");
        }
        XtaskCommand::TestOcr => {
            println!("xtask test-ocr stub — completed in M0.2");
        }
        XtaskCommand::CheckUpstreamSchemas => {
            println!("xtask check-upstream-schemas stub — completed in M0.2");
        }
    }
}
