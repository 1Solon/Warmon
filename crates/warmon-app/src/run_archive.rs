//! `.partial.log` crash-salvage writer & `logs/runs/{arbi,pt}/<run_id>.log.gz` archiver (`M5.1`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::AppError;

/// Write an in-progress run log safely to `<data_dir>/logs/runs/<kind>/<run_id>.partial.log`.
pub fn append_partial_run_log(
    data_dir: &Path,
    kind: &str,
    run_id: &str,
    line: &str,
) -> Result<PathBuf, AppError> {
    let dir = data_dir.join("logs").join("runs").join(kind);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{run_id}.partial.log"));
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(file, "{line}")?;
    Ok(path)
}

/// Finalize a `.partial.log` into a compressed `<run_id>.log.gz` archive and remove the partial file.
pub fn finalize_partial_run_log(
    data_dir: &Path,
    kind: &str,
    run_id: &str,
) -> Result<Option<String>, AppError> {
    let dir = data_dir.join("logs").join("runs").join(kind);
    let partial = dir.join(format!("{run_id}.partial.log"));
    if !partial.exists() {
        return Ok(None);
    }
    let raw = fs::read(&partial)?;
    let gz_path = dir.join(format!("{run_id}.log.gz"));
    let out_file = File::create(&gz_path)?;
    let mut enc = GzEncoder::new(out_file, Compression::default());
    enc.write_all(&raw)?;
    enc.finish()?;
    let _ = fs::remove_file(&partial);
    Ok(Some(format!("logs/runs/{kind}/{run_id}.log.gz")))
}

/// Discover and salvage any leftover `.partial.log` files left behind by a crash.
pub fn salvage_partial_run_logs(
    data_dir: &Path,
    kind: &str,
) -> Result<Vec<(String, String)>, AppError> {
    let dir = data_dir.join("logs").join("runs").join(kind);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut salvaged = Vec::new();
    for entry in fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        let fname = entry.file_name().to_string_lossy().into_owned();
        if let Some(run_id) = fname.strip_suffix(".partial.log") {
            let content = fs::read_to_string(&path)?;
            let _ = finalize_partial_run_log(data_dir, kind, run_id)?;
            salvaged.push((run_id.to_owned(), content));
        }
    }
    Ok(salvaged)
}

/// Read an archived `.log.gz` run log back as UTF-8 text.
pub fn read_archived_run_log(data_dir: &Path, relpath: &str) -> Result<String, AppError> {
    let full = data_dir.join(relpath);
    let file = File::open(full)?;
    let mut dec = GzDecoder::new(file);
    let mut out = String::new();
    dec.read_to_string(&mut out)?;
    Ok(out)
}
