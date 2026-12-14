//! Single `warmon` executable entrypoint with pre-GPUI CLI dispatch.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use warmon_app::{AppBootConfig, AppHandle};
use warmon_domain::TriggerAction;
use warmon_ui::cli::{CliArgs, CliCommand, resolve_data_dir};

fn main() -> Result<()> {
    let args = CliArgs::parse();
    let data_dir = resolve_data_dir(args.data_dir.as_ref());

    // Pre-GPUI subcommand dispatch (never initializes GPU/display server).
    if let Some(cmd) = args.command {
        return match cmd {
            CliCommand::Trigger { action } => {
                let parsed = TriggerAction::parse_cli(&action)?;
                warmon_app::send_trigger_sync(&data_dir, parsed)?;
                Ok(())
            }
            CliCommand::Replay { path } => {
                let summary = warmon_app::replay_file(&path)?;
                println!("{}", serde_json::to_string_pretty(&summary)?);
                Ok(())
            }
        };
    }

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let Some(app_handle) = AppHandle::boot_single_instance(&AppBootConfig {
        data_dir,
        safe_mode: args.safe_mode,
    })?
    else {
        // Another instance owns this profile and has been notified to focus.
        return Ok(());
    };

    let initial_route = args
        .route
        .as_deref()
        .and_then(warmon_ui::router::Route::parse_cli_route);
    warmon_ui::run_gui_with_route(Arc::new(app_handle), initial_route);
    Ok(())
}
