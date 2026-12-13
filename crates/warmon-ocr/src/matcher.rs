//! Catalog fuzzy matcher, sign-strict Riven token normalizer, and Relic Era classifier.

use serde::{Deserialize, Serialize};

/// Clean OCR reward text (inserting camelCase spaces and filtering stray symbols).
pub fn clean_reward_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let chars: Vec<char> = s.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0
            && c.is_ascii_uppercase()
            && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit())
        {
            out.push(' ');
        }
        if c.is_ascii_alphanumeric() || matches!(c, ' ' | '&' | '\'' | '-') {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Alphanumeric lowercase normalizer for Relic reward comparison.
pub fn norm_reward_alnum(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

/// Sign-strict Riven token normalizer: preserves `+`, `-`, `.`, and `%` (mapping `,` -> `.`),
/// ignoring whitespace and case so dropping a negative curse `-` sign ALWAYS fails!
pub fn norm_riven_strict(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter_map(|c| match c {
            ',' => Some('.'),
            'a'..='z' | '0'..='9' | '+' | '-' | '.' | '%' => Some(c),
            _ => None,
        })
        .collect()
}

/// Compute Levenshtein edit distance between two ASCII-normalized strings.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let m = a_bytes.len();
    let n = b_bytes.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_bytes[i - 1] != b_bytes[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuzzyCatalogMatch {
    pub matched_name: String,
    pub score: f32,
}

/// Resolve a raw OCR reward string against a list of canonical catalog reward names using
/// normalized Levenshtein similarity + `2 X Forma Blueprint` prefix preservation.
pub fn resolve_reward_catalog(
    raw_ocr: &str,
    catalog_names: &[String],
) -> Option<FuzzyCatalogMatch> {
    let raw_norm = norm_reward_alnum(raw_ocr);
    if raw_norm.is_empty() {
        return None;
    }

    let mut best: Option<FuzzyCatalogMatch> = None;
    for candidate in catalog_names {
        let cand_norm = norm_reward_alnum(candidate);
        if cand_norm.is_empty() {
            continue;
        }
        let max_len = raw_norm.len().max(cand_norm.len()) as f32;
        let dist = levenshtein(&raw_norm, &cand_norm) as f32;
        let sim = (1.0 - dist / max_len).clamp(0.0, 1.0);
        // Bonus when one contains the other (handles minor leading/trailing noise).
        let contains_bonus = if raw_norm.contains(&cand_norm) || cand_norm.contains(&raw_norm) {
            0.08
        } else {
            0.0
        };
        let score = (sim + contains_bonus).min(1.0);
        if best.as_ref().is_none_or(|b| score > b.score) {
            best = Some(FuzzyCatalogMatch {
                matched_name: candidate.clone(),
                score,
            });
        }
    }

    best.filter(|m| m.score >= 0.58)
}

/// Detect canonical Void Relic Era (`Lith`, `Meso`, `Neo`, `Axi`, `Requiem`, `Omnia`) from OCR text.
pub fn classify_relic_era(raw_text: &str) -> Option<&'static str> {
    let lower = raw_text.to_ascii_lowercase();
    for (needle, era) in [
        ("requiem", "Requiem"),
        ("omnia", "Omnia"),
        ("lith", "Lith"),
        ("meso", "Meso"),
        ("neo", "Neo"),
        ("axi", "Axi"),
    ] {
        if lower.contains(needle) {
            return Some(era);
        }
    }
    None
}
