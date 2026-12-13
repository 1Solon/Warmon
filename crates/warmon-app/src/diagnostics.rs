//! Always-on `PrivacyScrubber` log scrubbing, default-sanitized raw run-log export,
//! `Diagnostic Bundle` `.zip` exporter, ROI-only `20`-capture OCR debug ring buffer, and
//! Settings maintenance (`Clear Caches`, `Purge OCR Debug`, `Factory Reset`) (`M6.2`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use warmon_domain::PrivacyScrubber;
use warmon_storage::DataPaths;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::AppError;

pub const OCR_DEBUG_RING_CAPACITY: usize = 20;

/// Scrub raw run-log text before export (default sanitized).
pub fn sanitize_run_log_for_export(raw_log: &str, scrubber: &PrivacyScrubber) -> String {
    scrubber.scrub(raw_log)
}

/// Write an ROI-only OCR debug crop into `<data_dir>/ocr-debug/`, enforcing the `20`-capture
/// ring buffer cap by pruning oldest files automatically.
pub fn write_ocr_debug_roi_capture(
    paths: &DataPaths,
    filename: &str,
    png_bytes: &[u8],
) -> Result<PathBuf, AppError> {
    let dir = paths.root().join("ocr-debug");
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

    let scrubbed_health = scrubber.scrub(health_summary_json);
    writer
        .start_file("health.json", opts)
        .map_err(|e| AppError::Runtime(format!("zip health.json: {e}")))?;
    writer.write_all(scrubbed_health.as_bytes())?;

    let scrubbed_logs = scrubber.scrub(recent_logs);
    writer
        .start_file("warmon.scrubbed.log", opts)
        .map_err(|e| AppError::Runtime(format!("zip warmon.scrubbed.log: {e}")))?;
    writer.write_all(scrubbed_logs.as_bytes())?;

    for (name, cfg_path) in [
        ("config.redacted.toml", paths.config_toml()),
        ("overlay.redacted.toml", paths.overlay_toml()),
        ("workspaces.redacted.toml", paths.workspaces_toml()),
    ] {
        if cfg_path.exists()
            && let Ok(raw) = fs::read_to_string(&cfg_path)
        {
            writer
                .start_file(name, opts)
                .map_err(|e| AppError::Runtime(format!("zip {name}: {e}")))?;
            writer.write_all(scrubber.scrub(&raw).as_bytes())?;
        }
    }

    writer
        .finish()
        .map_err(|e| AppError::Runtime(format!("zip finish: {e}")))?;
    Ok(())
}

/// Settings -> Maintenance: clear disposable caches (`cache.db`, icon cache) while keeping `user.db`.
pub fn clear_disposable_caches(paths: &DataPaths) -> Result<(), AppError> {
    for p in [paths.cache_db(), paths.root().join("icons")] {
        if p.is_dir() {
            let _ = fs::remove_dir_all(&p);
        } else if p.exists() {
            let _ = fs::remove_file(&p);
        }
    }
    Ok(())
}

/// Settings -> Maintenance: purge all ROI debug captures under `<data_dir>/ocr-debug/`.
pub fn purge_ocr_debug(paths: &DataPaths) -> Result<(), AppError> {
    let dir = paths.root().join("ocr-debug");
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

/// Settings -> Maintenance: factory reset wipes `<data_dir>` contents safely.
pub fn factory_reset_data_dir(paths: &DataPaths) -> Result<(), AppError> {
    for target in [
        paths.user_db(),
        paths.cache_db(),
        paths.config_toml(),
        paths.overlay_toml(),
        paths.workspaces_toml(),
        paths.root().join("icons"),
        paths.root().join("ocr-debug"),
        paths.root().join("logs"),
    ] {
        if target.is_dir() {
            let _ = fs::remove_dir_all(&target);
        } else if target.exists() {
            let _ = fs::remove_file(&target);
        }
    }
    Ok(())
}
