//! Pure safe Rust byte-buffer scanners for `?accountId=&nonce=` tokens and resident
//! `"LastInventorySync":{"$oid":"<24-hex>"}` JSON snapshots (shared by Windows and Linux).

use std::collections::HashMap;

use crate::traits::{GameAuthToken, MemoryReadError};

/// Scan raw memory chunks for `?accountId=<24-hex>&nonce=<1..24 digits>` (or `&accountId=...`)
/// and select the unique highest-frequency match down to `1x` (refusing ties as `CrumbsAmbiguous`).
pub fn extract_best_authz_token(
    pid: u32,
    chunks: &[&[u8]],
) -> Result<GameAuthToken, MemoryReadError> {
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for chunk in chunks {
        scan_chunk_for_tokens(chunk, &mut counts);
    }

    if counts.is_empty() {
        return Err(MemoryReadError::TokenNotFound);
    }

    let mut ranked: Vec<((String, String), usize)> = counts.into_iter().collect();
    ranked.sort_by_key(|a| std::cmp::Reverse(a.1));

    if ranked.len() >= 2 && ranked[0].1 == ranked[1].1 {
        return Err(MemoryReadError::CrumbsAmbiguous);
    }

    let ((account_id, nonce), _) = ranked.remove(0);
    Ok(GameAuthToken {
        pid,
        account_id,
        nonce,
    })
}

fn scan_chunk_for_tokens(buf: &[u8], counts: &mut HashMap<(String, String), usize>) {
    const NEEDLE: &[u8] = b"accountId=";
    let mut i = 0;
    while i + NEEDLE.len() + 24 + 7 < buf.len() {
        let Some(rel) = find_subslice(&buf[i..], NEEDLE) else {
            break;
        };
        let pos = i + rel;
        // Require `?` or `&` immediately before `accountId=`.
        let valid_prefix = pos > 0 && (buf[pos - 1] == b'?' || buf[pos - 1] == b'&');
        let id_start = pos + NEEDLE.len();
        let id_end = id_start + 24;
        if valid_prefix && id_end + 7 <= buf.len() {
            let id_bytes = &buf[id_start..id_end];
            if id_bytes.iter().all(u8::is_ascii_hexdigit) && &buf[id_end..id_end + 7] == b"&nonce="
            {
                let nonce_start = id_end + 7;
                let mut nonce_end = nonce_start;
                while nonce_end < buf.len()
                    && nonce_end - nonce_start < 24
                    && buf[nonce_end].is_ascii_digit()
                {
                    nonce_end += 1;
                }
                if nonce_end > nonce_start {
                    let account_id = String::from_utf8_lossy(id_bytes).to_ascii_lowercase();
                    let nonce = String::from_utf8_lossy(&buf[nonce_start..nonce_end]).into_owned();
                    *counts.entry((account_id, nonce)).or_insert(0) += 1;
                    i = nonce_end;
                    continue;
                }
            }
        }
        i = pos + NEEDLE.len();
    }
}

/// Extract a complete JSON object containing `"LastInventorySync":{"$oid":"<24-hex>"}` from a
/// stitched resident heap buffer (`[-8 MiB, +1 MiB]` around the marker).
pub fn extract_inventory_json_from_slice(buf: &[u8]) -> Result<Vec<u8>, MemoryReadError> {
    const MARKER: &[u8] = b"\"LastInventorySync\"";
    let Some(marker_pos) = find_subslice(buf, MARKER) else {
        return Err(MemoryReadError::SnapshotNotFound);
    };

    // Walk backward to find the outermost `{` enclosing the inventory JSON root.
    let mut start = None;
    let mut depth: i32 = 0;
    for idx in (0..marker_pos).rev() {
        match buf[idx] {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    // Check if there is an outer enclosing `{` before null bytes or non-JSON garbage.
                    start = Some(idx);
                    if idx == 0 || buf[idx - 1] == 0 {
                        break;
                    }
                } else {
                    depth -= 1;
                }
            }
            0 if start.is_some() => break,
            _ => {}
        }
    }

    let Some(json_start) = start else {
        return Err(MemoryReadError::SnapshotNotFound);
    };

    // Walk forward balancing braces (respecting JSON string escapes) to find the closing `}`.
    let mut brace_depth: i32 = 0;
    let mut in_string = false;
    let mut escape = false;
    for (offset, &b) in buf[json_start..].iter().enumerate() {
        if in_string {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' => brace_depth += 1,
            b'}' => {
                brace_depth -= 1;
                if brace_depth == 0 {
                    let candidate = &buf[json_start..=json_start + offset];
                    if candidate.len() > 32
                        && serde_json::from_slice::<serde_json::Value>(candidate).is_ok()
                    {
                        return Ok(candidate.to_vec());
                    }
                    break;
                }
            }
            _ => {}
        }
    }

    Err(MemoryReadError::SnapshotNotFound)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authz_scanner_picks_highest_frequency_and_rejects_ties() {
        let a =
            b"GET /api/inventory.php?accountId=507f1f77bcf86cd799439011&nonce=12345678 HTTP/1.1";
        let b = b"url&accountId=507f1f77bcf86cd799439011&nonce=12345678&foo=1";
        let c = b"old?accountId=aaaaaaaaaaaaaaaaaaaaaaaa&nonce=999";

        let tok = extract_best_authz_token(100, &[a, b, c]).expect("unique winner");
        assert_eq!(tok.account_id, "507f1f77bcf86cd799439011");
        assert_eq!(tok.nonce, "12345678");

        let tie = extract_best_authz_token(100, &[a, c]);
        assert_eq!(tie, Err(MemoryReadError::CrumbsAmbiguous));
    }

    #[test]
    fn inventory_heap_extractor_recovers_balanced_json() {
        let mut heap = vec![0u8; 32];
        let payload = br#"{"Suits":[],"MiscItems":[],"LastInventorySync":{"$oid":"675c11223344556677889900"},"RegularCredits":50000}"#;
        heap.extend_from_slice(payload);
        heap.extend_from_slice(&[0u8; 32]);

        let extracted = extract_inventory_json_from_slice(&heap).expect("extract json");
        assert_eq!(extracted, payload);
    }
}
