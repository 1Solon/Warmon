//! Pre-GPUI CLI argument parser for `warmon`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "warmon",
    version,
    about = "WarMon — Standalone Warframe Companion"
)]
pub struct CliArgs {
    /// Override the profile data directory (enables concurrent alt-account instances).
    #[arg(long, global = true, value_name = "PATH")]
    pub data_dir: Option<PathBuf>,

    /// Boot with built-in default theme and layout without overwriting user config files.
    #[arg(long, global = true)]
    pub safe_mode: bool,

    /// Optional initial route to open on startup (e.g. `world:dailies`, `inventory`, `foundry`).
    #[arg(long, global = true, value_name = "ROUTE")]
    pub route: Option<String>,

    #[command(subcommand)]
    pub command: Option<CliCommand>,
}

#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Send a trigger action to the running WarMon instance for this profile.
    Trigger {
        /// Action name (e.g., scan-relic-rewards, scan-riven, toggle-interactive-unlock, trade-rep).
        action: String,
    },
    /// Headlessly replay a log, `.log.gz`, or scenario fixture and print JSON events.
    Replay {
        /// Path to the log or fixture file.
        path: PathBuf,
    },
}

/// Resolve the active `<data_dir>` from `--data-dir` or OS standard application data directory.
pub fn resolve_data_dir(override_dir: Option<&PathBuf>) -> PathBuf {
    if let Some(dir) = override_dir {
        return dir.clone();
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("WarMon")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_global_flags_and_subcommands() {
        let parsed = CliArgs::try_parse_from([
            "warmon",
            "--data-dir",
            "/tmp/alt",
            "--safe-mode",
            "trigger",
            "scan-riven",
        ])
        .expect("parse cli");
        assert_eq!(parsed.data_dir, Some(PathBuf::from("/tmp/alt")));
        assert!(parsed.safe_mode);
        assert!(matches!(
            parsed.command,
            Some(CliCommand::Trigger { ref action }) if action == "scan-riven"
        ));
    }

    #[test]
    fn parses_replay_subcommand() {
        let parsed = CliArgs::try_parse_from(["warmon", "replay", "sample.log"]).expect("parse");
        assert!(matches!(
            parsed.command,
            Some(CliCommand::Replay { ref path }) if path == &PathBuf::from("sample.log")
        ));
    }

    #[test]
    fn parses_initial_route_flag() {
        let parsed =
            CliArgs::try_parse_from(["warmon", "--route", "world:dailies"]).expect("parse");
        assert_eq!(parsed.route.as_deref(), Some("world:dailies"));
    }
}
