//! Always-on `PrivacyScrubber` log scrubbing, `Diagnostic Bundle` `.zip` exporter,
//! ROI-only `20`-capture OCR debug ring buffer, and Settings maintenance (`Clear Caches`,
//! `Purge OCR Debug`, `Factory Reset`) (`M6.2`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use warmon_domain::{AppConfig, OverlayConfig, PrivacyScrubber, WorkspacesConfig};
use warmon_storage::{DataPaths, load_toml_or_default};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::AppError;

pub const OCR_DEBUG_RING_CAPACITY: usize = 20;

/// Allowlisted diagnostic summary of `config.toml` omitting account IDs, raw file paths,
/// webhook URL previews, Discord mention IDs, and custom filenames.
#[derive(Debug, Serialize)]
struct RedactedConfigSummary {
    ui_locale: String,
    game_data_locale: String,
    theme_preset: String,
    ui_scale: f32,
    setup_completed: bool,
    inventory_source: String,
    post_eom_heap_diff_enabled: bool,
    dbwin_enabled: bool,
    has_ee_log_override: bool,
    has_proton_log_override: bool,
    has_inventory_file_path: bool,
    has_alecaframe_file_path: bool,
    has_manual_account_id: bool,
    wfm_auto_ingame: bool,
    wfm_auto_close_trades: bool,
    wfm_owned_trickle_enabled: bool,
    ocr_debug_images_enabled: bool,
    webhook_target_count: usize,
    kim_optimize_mode: String,
    kim_romance_group_count: usize,
}

#[derive(Debug, Serialize)]
struct RedactedOverlaySummary {
    role_count: usize,
    enabled_roles: Vec<String>,
}

#[derive(Debug, Serialize)]
struct RedactedWorkspacesSummary {
    active_workspace: String,
    named_workspace_count: usize,
    sidebar_collapsed: bool,
    sidebar_width: u16,
}

/// Write an ROI-only OCR debug crop into `<data_dir>/debug/ocr/`, enforcing the `20`-capture
/// ring buffer cap by pruning oldest files automatically.
pub fn write_ocr_debug_roi_capture(
    paths: &DataPaths,
    filename: &str,
    png_bytes: &[u8],
) -> Result<PathBuf, AppError> {
    let dir = paths.ocr_debug_dir();
    fs::create_dir_all(&dir)?;
    let safe_name = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("roi.png");
    let dest = dir.join(safe_name);
    fs::write(&dest, png_bytes)?;

    // Enforce max-20 ring buffer.
    let mut entries: Vec<(PathBuf, std::time::SystemTime)> = fs::read_dir(&dir)?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let mt = e.metadata().ok()?.modified().ok()?;
            Some((p, mt))
        })
        .collect();
    if entries.len() > OCR_DEBUG_RING_CAPACITY {
        entries.sort_by_key(|(_, mt)| *mt);
        let to_drop = entries.len() - OCR_DEBUG_RING_CAPACITY;
        for (old_path, _) in entries.into_iter().take(to_drop) {
            let _ = fs::remove_file(old_path);
        }
    }
    Ok(dest)
}

/// Export a privacy-scrubbed `Diagnostic Bundle` `.zip` containing zero JWTs, zero webhook URLs,
/// zero Warframe session nonces, and zero raw OS usernames/home paths.
pub fn export_diagnostic_bundle_zip(
    paths: &DataPaths,
    dest_zip: &Path,
    health_summary_json: &str,
    recent_logs: &str,
    scrubber: &PrivacyScrubber,
) -> Result<(), AppError> {
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(dest_zip)?;
    let mut writer = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    let scrubbed_health = scrubber.scrub_json(health_summary_json);
    writer
        .start_file("health.json", opts)
        .map_err(|e| AppError::Runtime(format!("zip health.json: {e}")))?;
    writer.write_all(scrubbed_health.as_bytes())?;

    let scrubbed_logs = scrubber.scrub(recent_logs);
    writer
        .start_file("warmon.scrubbed.log", opts)
        .map_err(|e| AppError::Runtime(format!("zip warmon.scrubbed.log: {e}")))?;
    writer.write_all(scrubbed_logs.as_bytes())?;

    if paths.config_toml().exists() {
        let (cfg, parse_err): (AppConfig, _) = load_toml_or_default(&paths.config_toml())?;
        let summary = RedactedConfigSummary {
            ui_locale: cfg.ui_locale,
            game_data_locale: format!("{:?}", cfg.game_data_locale),
            theme_preset: cfg.theme_preset,
            ui_scale: cfg.ui_scale,
            setup_completed: cfg.setup_completed,
            inventory_source: format!("{:?}", cfg.inventory_source),
            post_eom_heap_diff_enabled: cfg.post_eom_heap_diff_enabled,
            dbwin_enabled: cfg.dbwin_enabled,
            has_ee_log_override: cfg.ee_log_override.is_some(),
            has_proton_log_override: cfg.proton_log_override.is_some(),
            has_inventory_file_path: cfg.inventory_file_path.is_some(),
            has_alecaframe_file_path: cfg.alecaframe_file_path.is_some(),
            has_manual_account_id: cfg.manual_account_id.is_some(),
            wfm_auto_ingame: cfg.wfm_auto_ingame,
            wfm_auto_close_trades: cfg.wfm_auto_close_trades,
            wfm_owned_trickle_enabled: cfg.wfm_owned_trickle_enabled,
            ocr_debug_images_enabled: cfg.ocr_debug_images_enabled,
            webhook_target_count: cfg.notifications.webhook_targets.len(),
            kim_optimize_mode: format!("{:?}", cfg.kim_optimize_mode),
            kim_romance_group_count: cfg.kim_romance_targets.len(),
        };
        let payload = serde_json::json!({
            "parse_error": parse_err.map(|e| scrubber.scrub(&e)),
            "summary": summary,
        });
        let raw_json = serde_json::to_string_pretty(&payload)
            .map_err(|e| AppError::Runtime(format!("serialize config summary: {e}")))?;
        let rendered = scrubber.scrub(&raw_json);
        writer
            .start_file("config.redacted.json", opts)
            .map_err(|e| AppError::Runtime(format!("zip config.redacted.json: {e}")))?;
        writer.write_all(rendered.as_bytes())?;
    }

    if paths.overlay_toml().exists() {
        let (ov, _): (OverlayConfig, _) = load_toml_or_default(&paths.overlay_toml())?;
        let summary = RedactedOverlaySummary {
            role_count: ov.roles.len(),
            enabled_roles: ov
                .roles
                .iter()
                .filter(|(_, c)| c.enabled)
                .map(|(r, _)| format!("{r:?}"))
                .collect(),
        };
        let raw_json = serde_json::to_string_pretty(&summary)
            .map_err(|e| AppError::Runtime(format!("serialize overlay summary: {e}")))?;
        let rendered = scrubber.scrub(&raw_json);
        writer
            .start_file("overlay.redacted.json", opts)
            .map_err(|e| AppError::Runtime(format!("zip overlay.redacted.json: {e}")))?;
        writer.write_all(rendered.as_bytes())?;
    }

    if paths.workspaces_toml().exists() {
        let (ws, _): (WorkspacesConfig, _) = load_toml_or_default(&paths.workspaces_toml())?;
        let active = ws.active();
        let summary = RedactedWorkspacesSummary {
            active_workspace: ws.active_workspace.clone(),
            named_workspace_count: ws.named.len(),
            sidebar_collapsed: active.sidebar_collapsed,
            sidebar_width: active.sidebar_width,
        };
        let raw_json = serde_json::to_string_pretty(&summary)
            .map_err(|e| AppError::Runtime(format!("serialize workspaces summary: {e}")))?;
        let rendered = scrubber.scrub(&raw_json);
        writer
            .start_file("workspaces.redacted.json", opts)
            .map_err(|e| AppError::Runtime(format!("zip workspaces.redacted.json: {e}")))?;
        writer.write_all(rendered.as_bytes())?;
    }

    writer
        .finish()
        .map_err(|e| AppError::Runtime(format!("zip finish: {e}")))?;
    Ok(())
}

fn remove_path_if_exists(path: &Path) -> Result<(), AppError> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Settings -> Maintenance: clear disposable caches (`cache.db` + sidecars, canonical icon cache)
/// while keeping `user.db`.
pub fn clear_disposable_caches(paths: &DataPaths) -> Result<(), AppError> {
    let cache_db = paths.cache_db();
    let mut cache_wal = cache_db.as_os_str().to_os_string();
    cache_wal.push("-wal");
    let mut cache_shm = cache_db.as_os_str().to_os_string();
    cache_shm.push("-shm");
    for p in [
        cache_db,
        PathBuf::from(cache_wal),
        PathBuf::from(cache_shm),
        paths.icon_cache_dir(),
        // Also clean any legacy `<data_dir>/icons` directory from pre-canonical builds.
        paths.root().join("icons"),
    ] {
        remove_path_if_exists(&p)?;
    }
    Ok(())
}

/// Settings -> Maintenance: purge all ROI debug captures under `<data_dir>/debug/ocr/`.
pub fn purge_ocr_debug(paths: &DataPaths) -> Result<(), AppError> {
    remove_path_if_exists(&paths.ocr_debug_dir())?;
    // Also clean any legacy `<data_dir>/ocr-debug` directory.
    remove_path_if_exists(&paths.root().join("ocr-debug"))?;
    Ok(())
}

/// Settings -> Maintenance: factory reset wipes `<data_dir>` contents safely.
pub fn factory_reset_data_dir(paths: &DataPaths) -> Result<(), AppError> {
    let user_db = paths.user_db();
    let mut user_wal = user_db.as_os_str().to_os_string();
    user_wal.push("-wal");
    let mut user_shm = user_db.as_os_str().to_os_string();
    user_shm.push("-shm");
    clear_disposable_caches(paths)?;
    purge_ocr_debug(paths)?;
    for target in [
        user_db,
        PathBuf::from(user_wal),
        PathBuf::from(user_shm),
        paths.config_toml(),
        paths.overlay_toml(),
        paths.workspaces_toml(),
        paths.app_logs_dir(),
        paths.root().join("logs"),
    ] {
        remove_path_if_exists(&target)?;
    }
    Ok(())
}
