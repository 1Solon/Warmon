//! Offline catalog/Baro seed builder (`cargo xtask build-seed`) and verifier.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::assets::sha256_file;

#[derive(Debug, Serialize, Deserialize)]
pub struct SeedManifest {
    pub schema_version: u32,
    pub kind: String,
    pub seed_file: String,
    pub sha256: String,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub counts: SeedCounts,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SeedCounts {
    pub catalog_items: usize,
    pub catalog_relics: usize,
    pub wfm_items: usize,
    pub baro_visits: usize,
    pub arbi_schedule: usize,
}

pub fn seed_cache_dir(root: &Path) -> PathBuf {
    root.join(".cache").join("seed")
}

pub fn build_seed(root: &Path, synthetic: bool) -> Result<()> {
    let out_dir = seed_cache_dir(root);
    fs::create_dir_all(&out_dir)?;

    let (raw_json, kind) = if synthetic {
        let fixture = root
            .join("tests")
            .join("fixtures")
            .join("seed")
            .join("synthetic_seed.json");
        let bytes = fs::read(&fixture)
            .with_context(|| format!("missing synthetic seed fixture at {}", fixture.display()))?;
        (bytes, "synthetic".to_owned())
    } else {
        fetch_live_seed_bundle(root)?
    };

    let parsed: Value = serde_json::from_slice(&raw_json).context("invalid seed JSON")?;
    let counts = validate_sanity_floors(&parsed, synthetic)?;

    let compressed =
        zstd::stream::encode_all(raw_json.as_slice(), 9).context("zstd compression failed")?;
    let seed_path = out_dir.join("seed-baseline.zst");
    fs::write(&seed_path, &compressed)?;

    let sha256 = sha256_file(&seed_path)?;
    let manifest = SeedManifest {
        schema_version: 1,
        kind,
        seed_file: "seed-baseline.zst".to_owned(),
        sha256,
        compressed_bytes: compressed.len() as u64,
        uncompressed_bytes: raw_json.len() as u64,
        counts,
    };
    fs::write(
        out_dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;

    println!(
        "[xtask] Built {} ({} bytes compressed, {} items, {} relics, {} WFM items)",
        seed_path.display(),
        manifest.compressed_bytes,
        manifest.counts.catalog_items,
        manifest.counts.catalog_relics,
        manifest.counts.wfm_items
    );
    Ok(())
}

pub fn verify_seed(root: &Path) -> Result<()> {
    let out_dir = seed_cache_dir(root);
    let manifest_path = out_dir.join("manifest.json");
    if !manifest_path.exists() {
        bail!(
            "seed manifest missing at {} — run `cargo xtask build-seed`",
            manifest_path.display()
        );
    }
    let manifest: SeedManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    let seed_path = out_dir.join(&manifest.seed_file);
    if !seed_path.exists() {
        bail!("missing staged seed file: {}", seed_path.display());
    }
    let actual = sha256_file(&seed_path)?;
    if actual != manifest.sha256 {
        bail!(
            "seed SHA-256 mismatch: expected {}, got {actual}",
            manifest.sha256
        );
    }
    // Verify zstd decompression succeeds cleanly.
    let compressed = fs::read(&seed_path)?;
    let decompressed =
        zstd::stream::decode_all(compressed.as_slice()).context("corrupt seed zstd stream")?;
    let parsed: Value = serde_json::from_slice(&decompressed)?;
    let _ = validate_sanity_floors(&parsed, manifest.kind == "synthetic")?;
    Ok(())
}

fn validate_sanity_floors(doc: &Value, synthetic: bool) -> Result<SeedCounts> {
    let array_len = |key: &str| doc.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    let counts = SeedCounts {
        catalog_items: array_len("catalog_items"),
        catalog_relics: array_len("catalog_relics"),
        wfm_items: array_len("wfm_items"),
        baro_visits: array_len("baro_visits"),
        arbi_schedule: array_len("arbi_schedule"),
    };

    let (min_items, min_relics, min_wfm, min_baro) = if synthetic {
        (10, 2, 10, 1)
    } else {
        (1_000, 100, 1_000, 1)
    };

    if counts.catalog_items < min_items {
        bail!(
            "seed sanity floor failed: catalog_items={} < {min_items}",
            counts.catalog_items
        );
    }
    if counts.catalog_relics < min_relics {
        bail!(
            "seed sanity floor failed: catalog_relics={} < {min_relics}",
            counts.catalog_relics
        );
    }
    if counts.wfm_items < min_wfm {
        bail!(
            "seed sanity floor failed: wfm_items={} < {min_wfm}",
            counts.wfm_items
        );
    }
    if counts.baro_visits < min_baro {
        bail!(
            "seed sanity floor failed: baro_visits={} < {min_baro}",
            counts.baro_visits
        );
    }
    Ok(counts)
}

fn fetch_live_seed_bundle(root: &Path) -> Result<(Vec<u8>, String)> {
    let client = reqwest::blocking::Client::builder()
        .user_agent("WarMon-xtask/0.1.0 (+https://github.com/warmon-app/warmon)")
        .timeout(std::time::Duration::from_secs(60))
        .build()?;

    println!("[xtask] Fetching live WFM v2/items catalog...");
    let wfm_resp: Value = client
        .get("https://api.warframe.market/v2/items")
        .header("Platform", "pc")
        .header("Language", "en")
        .send()?
        .error_for_status()?
        .json()?;
    let wfm_items = wfm_resp
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .context("WFM /v2/items missing `data` array")?;

    println!("[xtask] Fetching live WFCD Relics.json...");
    let relics_raw: Vec<Value> = client
        .get("https://cdn.jsdelivr.net/npm/@wfcd/items@latest/data/json/Relics.json")
        .send()?
        .error_for_status()?
        .json()?;

    println!("[xtask] Fetching live browse.wf/arbys.txt...");
    let arbys_txt = client
        .get("https://browse.wf/arbys.txt")
        .send()?
        .error_for_status()?
        .text()?;
    let arbi_schedule: Vec<Value> = arbys_txt
        .lines()
        .filter_map(|line| {
            let (ts, node) = line.trim().split_once(',')?;
            let epoch_sec: i64 = ts.parse().ok()?;
            Some(serde_json::json!({ "epoch_sec": epoch_sec, "node_id": node }))
        })
        .collect();

    // Seed baseline Baro visits from committed fixture baseline so day-1 Baro history is always populated.
    let fixture = root
        .join("tests")
        .join("fixtures")
        .join("seed")
        .join("synthetic_seed.json");
    let base_doc: Value = serde_json::from_slice(&fs::read(&fixture)?)?;
    let baro_visits = base_doc
        .get("baro_visits")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    // Normalize WFM items + relics into seed payload.
    let catalog_items: Vec<Value> = wfm_items
        .iter()
        .map(|it| {
            let slug = it.get("slug").and_then(Value::as_str).unwrap_or_default();
            let game_ref = it
                .get("gameRef")
                .and_then(Value::as_str)
                .unwrap_or(slug)
                .replacen("/Lotus/StoreItems/", "/Lotus/", 1);
            let name = it
                .pointer("/i18n/en/name")
                .and_then(Value::as_str)
                .unwrap_or(slug);
            serde_json::json!({
                "internal_path": game_ref,
                "category": "Market",
                "name_en": name,
                "localized_names": { "en": name },
                "tradable": true,
                "vaulted": it.get("vaulted").and_then(Value::as_bool).unwrap_or(false),
                "ducats": it.get("ducats").and_then(Value::as_i64),
                "max_rank": it.get("maxRank").and_then(Value::as_i64),
            })
        })
        .collect();

    let bundle = serde_json::json!({
        "schema_version": 1,
        "kind": "live",
        "catalog_items": catalog_items,
        "catalog_relics": relics_raw,
        "wfm_items": wfm_items,
        "arbi_schedule": arbi_schedule,
        "baro_visits": baro_visits,
    });
    Ok((serde_json::to_vec(&bundle)?, "live".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_seed_passes_sanity_floors() {
        let root = crate::workspace_root();
        let fixture = root.join("tests/fixtures/seed/synthetic_seed.json");
        let parsed: Value =
            serde_json::from_slice(&fs::read(fixture).expect("read fixture")).expect("json");
        let counts = validate_sanity_floors(&parsed, true).expect("sanity floors");
        assert!(counts.catalog_items >= 15);
        assert!(counts.catalog_relics >= 3);
        assert!(counts.wfm_items >= 15);
        assert!(counts.baro_visits >= 2);
    }
}
