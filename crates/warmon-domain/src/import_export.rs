//! Pure two-phase GDPR/AlecaFrame import parsers, Layer-1 `SHA-256` & Layer-2 `±24h` 1:1
//! deduplication, hardened formula-safe RFC-4180 CSV exporter, and validated `2 MiB`
//! customization JSON codec (`M6.1`–`M6.2`, `08-imports-backups-and-privacy.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{TradeDirection, TradeItemLine, TradeRecord};

pub const MAX_GDPR_IMPORT_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_GDPR_ROWS: usize = 50_000;
pub const MAX_ITEMS_PER_TRADE: usize = 12;
pub const MAX_CUSTOMIZATION_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const LIVE_OVERLAP_WINDOW_MS: i64 = 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateFormatHint {
    #[default]
    Auto,
    Mdy,
    Dmy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedTradeImport {
    pub inferred_date_format: DateFormatHint,
    pub total_rows_seen: usize,
    pub parsed_trades: Vec<TradeRecord>,
    pub skipped_duplicates: usize,
    pub warnings: Vec<String>,
}

/// Infer column-wide `MDY` vs `DMY` from a slice of slash/dash date strings (`MM/DD/YYYY` vs `DD/MM/YYYY`).
pub fn infer_column_date_format(samples: &[&str], hint: DateFormatHint) -> DateFormatHint {
    if hint != DateFormatHint::Auto {
        return hint;
    }
    let mut must_be_dmy = 0usize;
    let mut must_be_mdy = 0usize;
    for s in samples {
        let date_part = s.split_whitespace().next().unwrap_or("");
        let sep = if date_part.contains('/') { '/' } else { '-' };
        let parts: Vec<&str> = date_part.split(sep).collect();
        if parts.len() == 3
            && let (Ok(a), Ok(b)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
            && parts[0].len() <= 2
        {
            if a > 12 && b <= 12 {
                must_be_dmy += 1;
            } else if b > 12 && a <= 12 {
                must_be_mdy += 1;
            }
        }
    }
    if must_be_dmy > must_be_mdy {
        DateFormatHint::Dmy
    } else {
        DateFormatHint::Mdy
    }
}

/// Parse a date string under resolved `DateFormatHint` into approximate UTC epoch milliseconds.
pub fn parse_gdpr_date_ms(raw: &str, fmt: DateFormatHint) -> Option<i64> {
    let trimmed = raw.trim();
    // ISO-8601 `YYYY-MM-DD...`
    if trimmed.len() >= 10
        && trimmed.as_bytes().get(4) == Some(&b'-')
        && trimmed.as_bytes().get(7) == Some(&b'-')
    {
        let y: i64 = trimmed.get(0..4)?.parse().ok()?;
        let m: i64 = trimmed.get(5..7)?.parse().ok()?;
        let d: i64 = trimmed.get(8..10)?.parse().ok()?;
        return ymd_to_epoch_ms(y, m, d);
    }
    let date_part = trimmed.split_whitespace().next()?;
    let sep = if date_part.contains('/') { '/' } else { '-' };
    let parts: Vec<&str> = date_part.split(sep).collect();
    if parts.len() != 3 {
        return None;
    }
    let first: i64 = parts[0].parse().ok()?;
    let second: i64 = parts[1].parse().ok()?;
    let year: i64 = parts[2].parse().ok()?;
    let (month, day) = match fmt {
        DateFormatHint::Dmy => (second, first),
        DateFormatHint::Mdy | DateFormatHint::Auto => (first, second),
    };
    ymd_to_epoch_ms(year, month, day)
}

fn ymd_to_epoch_ms(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1970..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant civil-from-days formula (exact UTC midnight ms).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400_000)
}

/// Compute Layer-1 deterministic `SHA-256` `source_record_id` for a GDPR/AlecaFrame row.
pub fn compute_source_record_id(source: &str, canonical_row: &str) -> String {
    let mut h = Sha256::new();
    h.update(source.as_bytes());
    h.update(b":");
    h.update(canonical_row.as_bytes());
    hex::encode(h.finalize())
}

/// Stage a GDPR trade CSV (`Date,Direction,Partner,Platinum,Items`) with `50 MiB` / `50k` rows /
/// `12` items/trade caps, column-wide MDY/DMY inference, Layer-1 `SHA-256` ID, and Layer-2 `±24h`
/// 1:1 live-trade overlap deduplication.
pub fn stage_gdpr_trade_csv(
    bytes: &[u8],
    date_hint: DateFormatHint,
    existing_trades: &[TradeRecord],
    batch_id: &str,
) -> Result<StagedTradeImport, String> {
    if bytes.len() > MAX_GDPR_IMPORT_BYTES {
        return Err(format!(
            "GDPR import exceeds 50 MiB cap ({} bytes)",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "GDPR CSV must be valid UTF-8".to_owned())?;
    let mut lines = text.lines();
    let _header = lines.next().ok_or_else(|| "empty GDPR CSV".to_owned())?;

    let rows: Vec<Vec<String>> = lines
        .filter(|l| !l.trim().is_empty())
        .take(MAX_GDPR_ROWS + 1)
        .map(parse_csv_row)
        .collect();
    if rows.len() > MAX_GDPR_ROWS {
        return Err(format!("GDPR CSV exceeds {MAX_GDPR_ROWS} row cap"));
    }

    let date_samples: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.first().map(String::as_str))
        .collect();
    let resolved_fmt = infer_column_date_format(&date_samples, date_hint);

    // Track consumed live trades for Layer-2 1:1 ±24h overlap dedup.
    let mut live_consumed = vec![false; existing_trades.len()];
    let mut parsed_trades = Vec::new();
    let mut skipped_duplicates = 0usize;
    let mut warnings = Vec::new();

    for (idx, cols) in rows.iter().enumerate() {
        if cols.len() < 4 {
            warnings.push(format!("Row {} skipped: fewer than 4 columns", idx + 2));
            continue;
        }
        let Some(ts_ms) = parse_gdpr_date_ms(&cols[0], resolved_fmt) else {
            warnings.push(format!(
                "Row {} skipped: unparseable date {:?}",
                idx + 2,
                cols[0]
            ));
            continue;
        };
        let trade_type = match cols[1].trim().to_ascii_lowercase().as_str() {
            "sale" | "sell" | "sold" => "sale".to_owned(),
            "purchase" | "buy" | "bought" => "purchase".to_owned(),
            _ => "swap".to_owned(),
        };
        let partner = (!cols[2].trim().is_empty()).then(|| cols[2].trim().to_owned());
        let plat = cols[3].trim().parse::<i64>().unwrap_or(0).abs();
        let (plat_gained, plat_spent) = match trade_type.as_str() {
            "sale" => (plat, 0),
            "purchase" => (0, plat),
            _ => (0, 0),
        };
        let raw_items = cols.get(4).map_or("", String::as_str);
        let items: Vec<TradeItemLine> = raw_items
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(MAX_ITEMS_PER_TRADE)
            .map(|name| TradeItemLine {
                direction: if trade_type == "sale" {
                    TradeDirection::Given
                } else {
                    TradeDirection::Received
                },
                internal_path: None,
                market_slug: None,
                item_name: name.to_owned(),
                quantity: 1,
                mod_rank: -1,
                subtype: String::new(),
            })
            .collect();

        let canonical = format!(
            "{ts_ms}|{trade_type}|{plat_gained}|{plat_spent}|{}",
            items
                .iter()
                .map(|i| i.item_name.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
        let src_id = compute_source_record_id("gdpr", &canonical);

        // Layer-1 dedup: exact source_record_id match.
        if existing_trades
            .iter()
            .any(|t| t.source_record_id.as_deref() == Some(src_id.as_str()))
        {
            skipped_duplicates += 1;
            continue;
        }

        // Layer-2 dedup: 1:1 ±24h overlap against an existing live trade with matching plat + type.
        if let Some((pos, _)) = existing_trades.iter().enumerate().find(|(i, t)| {
            !live_consumed[*i]
                && t.source == "live"
                && t.trade_type == trade_type
                && t.plat_gained == plat_gained
                && t.plat_spent == plat_spent
                && (t.occurred_at_ms - ts_ms).abs() <= LIVE_OVERLAP_WINDOW_MS
        }) {
            live_consumed[pos] = true;
            skipped_duplicates += 1;
            continue;
        }

        parsed_trades.push(TradeRecord {
            id: format!("gdpr-{batch_id}-{idx}"),
            occurred_at_ms: ts_ms,
            trade_type,
            partner_name: partner,
            plat_gained,
            plat_spent,
            credits_tax: None,
            source: "gdpr".to_owned(),
            source_record_id: Some(src_id),
            import_batch_id: Some(batch_id.to_owned()),
            log_stamp: None,
            notes: None,
            edited_at_ms: None,
            items,
        });
    }

    Ok(StagedTradeImport {
        inferred_date_format: resolved_fmt,
        total_rows_seen: rows.len(),
        parsed_trades,
        skipped_duplicates,
        warnings,
    })
}

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    let _ = chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' if cur.is_empty() => in_quotes = true,
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            other => cur.push(other),
        }
    }
    fields.push(cur);
    fields
}

// ============================================================================
// 2. Hardened Formula-Safe RFC-4180 CSV Exporter (`include_partner_names = false` default)
// ============================================================================

/// Neutralize spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`) and apply RFC-4180 quoting.
pub fn escape_formula_safe_csv_cell(raw: &str) -> String {
    let neutralized = match raw.chars().next() {
        Some('=' | '+' | '-' | '@' | '\t' | '\r') => format!("'{raw}"),
        _ => raw.to_owned(),
    };
    if neutralized.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

/// Export trades as hardened RFC-4180 CSV with formula-injection neutralization and partner names
/// omitted by default (`include_partner_names = false`).
pub fn export_trades_csv(trades: &[TradeRecord], include_partner_names: bool) -> String {
    let mut out =
        String::from("id,occurred_at_ms,trade_type,plat_gained,plat_spent,partner,items,notes\r\n");
    for tr in trades {
        let partner = if include_partner_names {
            tr.partner_name.as_deref().unwrap_or("")
        } else {
            ""
        };
        let items = tr
            .items
            .iter()
            .map(|i| format!("{} x{}", i.item_name, i.quantity))
            .collect::<Vec<_>>()
            .join("; ");
        let cells = [
            escape_formula_safe_csv_cell(&tr.id),
            tr.occurred_at_ms.to_string(),
            escape_formula_safe_csv_cell(&tr.trade_type),
            tr.plat_gained.to_string(),
            tr.plat_spent.to_string(),
            escape_formula_safe_csv_cell(partner),
            escape_formula_safe_csv_cell(&items),
            escape_formula_safe_csv_cell(tr.notes.as_deref().unwrap_or("")),
        ];
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

// ============================================================================
// 3. Validated 2 MiB Customization JSON Import/Export (Secret Stripping + ` (Imported)` suffix)
// ============================================================================

const FORBIDDEN_SECRET_KEYS: [&str; 6] = [
    "jwt",
    "token",
    "webhook_url",
    "nonce",
    "password",
    "authorization",
];

fn strip_secrets_recursive(val: &mut Value) {
    match val {
        Value::Object(map) => {
            map.retain(|k, _| {
                let low = k.to_ascii_lowercase();
                !FORBIDDEN_SECRET_KEYS.iter().any(|bad| low.contains(bad))
            });
            for v in map.values_mut() {
                strip_secrets_recursive(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                strip_secrets_recursive(v);
            }
        }
        _ => {}
    }
}

/// Validate and sanitize an imported customization JSON payload (`<= 2 MiB`), stripping any
/// accidental secret fields and appending ` (Imported)` to its workspace/theme `name`.
pub fn import_customization_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_CUSTOMIZATION_JSON_BYTES {
        return Err(format!(
            "customization JSON exceeds 2 MiB cap ({} bytes)",
            bytes.len()
        ));
    }
    let mut val: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid customization JSON: {e}"))?;
    if !val.is_object() {
        return Err("customization JSON root must be an object".to_owned());
    }
    strip_secrets_recursive(&mut val);
    if let Some(obj) = val.as_object_mut()
        && let Some(name) = obj.get("name").and_then(Value::as_str)
        && !name.ends_with(" (Imported)")
    {
        obj.insert(
            "name".to_owned(),
            Value::String(format!("{name} (Imported)")),
        );
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn csv_exporter_neutralizes_every_formula_trigger_prefix(
            prefix in prop_oneof![
                Just('='),
                Just('+'),
                Just('-'),
                Just('@'),
                Just('\t'),
                Just('\r'),
            ],
            tail in "[A-Za-z0-9() ,\"!]{0,30}",
        ) {
            let raw = format!("{prefix}{tail}");
            let escaped = escape_formula_safe_csv_cell(&raw);
            let unquoted = escaped.strip_prefix('"').unwrap_or(&escaped);
            prop_assert!(
                unquoted.starts_with('\''),
                "formula cell {raw:?} was not neutralized: {escaped:?}"
            );
        }
    }

    #[test]
    fn gdpr_date_inference_dedup_and_customization_secret_stripping_work() {
        let csv = b"Date,Direction,Partner,Platinum,Items\n\
25/08/2026,sale,BuyerA,80,Ash Prime Set\n\
26/08/2026,purchase,SellerB,45,Loki Prime Chassis\n";
        let live_overlap = TradeRecord {
            id: "live-1".into(),
            occurred_at_ms: parse_gdpr_date_ms("2026-08-25", DateFormatHint::Auto).expect("ts")
                + 3_600_000,
            trade_type: "sale".into(),
            partner_name: Some("BuyerA".into()),
            plat_gained: 80,
            plat_spent: 0,
            credits_tax: None,
            source: "live".into(),
            source_record_id: None,
            import_batch_id: None,
            log_stamp: None,
            notes: None,
            edited_at_ms: None,
            items: Vec::new(),
        };

        let staged = stage_gdpr_trade_csv(csv, DateFormatHint::Auto, &[live_overlap], "b1")
            .expect("stage gdpr");
        assert_eq!(staged.inferred_date_format, DateFormatHint::Dmy);
        assert_eq!(
            staged.skipped_duplicates, 1,
            "±24h live overlap must dedup 1:1"
        );
        assert_eq!(staged.parsed_trades.len(), 1);

        // Partner names omitted by default in CSV export.
        let exported = export_trades_csv(&staged.parsed_trades, false);
        assert!(!exported.contains("SellerB"));

        // Customization import strips secrets and appends ` (Imported)`.
        let custom = br#"{"name":"Raid HUD","jwt":"SECRET_JWT","webhook_url":"https://discord.com/api/webhooks/1/2"}"#;
        let sanitized = import_customization_json(custom).expect("import custom");
        assert_eq!(sanitized["name"], "Raid HUD (Imported)");
        assert!(sanitized.get("jwt").is_none());
        assert!(sanitized.get("webhook_url").is_none());
    }
}
