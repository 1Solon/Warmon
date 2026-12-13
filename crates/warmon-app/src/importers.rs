//! Streaming `256 MiB` gzip-bomb-safe `EE.log` importer & two-phase `Stage -> Preview -> Commit`
//! trade batch importer with edit-preserving rollback (`M6.1`, `08-imports-backups-and-privacy.md`).

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use flate2::read::GzDecoder;
use warmon_domain::{
    ArbiRun, ArbiRunParser, DateFormatHint, GameEvent, GameEventKind, ImportBatch,
    ProfitTakerParser, ProfitTakerRun, StagedTradeImport, TelemetryInput, TelemetryReducer,
    stage_gdpr_trade_csv,
};
use warmon_storage::UserDb;

use crate::AppError;

/// Hard decompressed byte cap for streaming `.log` / `.log.gz` imports (`256 MiB`).
pub const MAX_EE_LOG_IMPORT_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct EeLogImportSummary {
    pub bytes_read: u64,
    pub lines_read: usize,
    pub events_detected: usize,
    pub arbi_runs: Vec<ArbiRun>,
    pub pt_runs: Vec<ProfitTakerRun>,
    pub trade_events: Vec<GameEvent>,
}

/// Stream a `.log` or `.log.gz` file through `TelemetryReducer`, `ArbiRunParser`, and
/// `ProfitTakerParser`, strictly aborting if decompressed bytes exceed `256 MiB` (gzip-bomb guard!).
pub fn import_ee_log_streaming(path: &Path) -> Result<EeLogImportSummary, AppError> {
    let file = File::open(path)?;
    let mut magic = [0u8; 2];
    let mut peek = File::open(path)?;
    let is_gz = peek.read(&mut magic).unwrap_or(0) == 2 && magic == [0x1F, 0x8B];

    if is_gz {
        let dec = GzDecoder::new(file);
        import_ee_log_from_reader(dec, MAX_EE_LOG_IMPORT_BYTES)
    } else {
        import_ee_log_from_reader(file, MAX_EE_LOG_IMPORT_BYTES)
    }
}

/// Stream any `Read` source (plain or decompressed) enforcing `max_bytes` so gzip bombs fail fast
/// with bounded RAM!
pub fn import_ee_log_from_reader<R: Read>(
    reader: R,
    max_bytes: u64,
) -> Result<EeLogImportSummary, AppError> {
    let mut limited = BufReader::new(reader.take(max_bytes.saturating_add(1)));
    let mut summary = EeLogImportSummary::default();
    let mut reducer = TelemetryReducer::new();
    let mut arbi = ArbiRunParser::new();
    let mut pt = ProfitTakerParser::new();

    let mut buf = Vec::with_capacity(4096);
    let mut virtual_ms: u64 = 1_000;

    loop {
        buf.clear();
        let n = limited.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        summary.bytes_read = summary.bytes_read.saturating_add(n as u64);
        if summary.bytes_read > max_bytes {
            return Err(AppError::Runtime(format!(
                "EE.log import exceeded {max_bytes}-byte limit (possible gzip bomb)"
            )));
        }
        summary.lines_read += 1;
        let line = String::from_utf8_lossy(&buf);
        let clean = line.trim_end_matches('\n').trim_end_matches('\r');

        let out = reducer.step(TelemetryInput::FileLine {
            now_ms: virtual_ms,
            line: clean.to_owned(),
        });
        summary.events_detected += out.events.len();
        for ev in out.events {
            if matches!(ev.event, GameEventKind::TradeCompleted { .. }) {
                summary.trade_events.push(ev);
            }
        }
        if let Some(run) = arbi.feed_line(clean, virtual_ms as i64) {
            summary.arbi_runs.push(run);
        }
        if let Some(run) = pt.feed_line(clean, virtual_ms as i64) {
            summary.pt_runs.push(run);
        }
        virtual_ms = virtual_ms.saturating_add(100);
    }

    Ok(summary)
}

/// Two-phase GDPR import: Phase 1 stages & previews without mutating `user.db`.
pub fn stage_gdpr_import_preview(
    user_db: &UserDb,
    csv_bytes: &[u8],
    date_hint: DateFormatHint,
    batch_id: &str,
) -> Result<StagedTradeImport, AppError> {
    let existing = user_db.load_trades()?;
    stage_gdpr_trade_csv(csv_bytes, date_hint, &existing, batch_id).map_err(AppError::Runtime)
}

/// Two-phase GDPR import: Phase 2 commits the staged `ImportBatch` + deduplicated trades into `user.db`.
pub fn commit_staged_gdpr_import(
    user_db: &UserDb,
    batch_id: &str,
    source_filename: &str,
    staged: &StagedTradeImport,
    now_ms: i64,
) -> Result<ImportBatch, AppError> {
    let mut inserted = 0i64;
    let batch = ImportBatch {
        id: batch_id.to_owned(),
        kind: "gdpr_trades".to_owned(),
        source_filename: source_filename.to_owned(),
        imported_at_ms: now_ms,
        inserted_count: staged.parsed_trades.len() as i64,
        skipped_count: staged.skipped_duplicates as i64,
        rolled_back_at_ms: None,
    };
    user_db.insert_import_batch(&batch)?;
    for tr in &staged.parsed_trades {
        if user_db.insert_trade(tr)? {
            inserted += 1;
        }
    }
    Ok(ImportBatch {
        inserted_count: inserted,
        ..batch
    })
}
