//! Blocking real-ORT OCR golden accuracy gate (`M4.1`, `docs/spec/12-testing-and-verification.md`):
//! Enforces when `ORT_DYLIB_PATH` + `WARMON_OCR_ASSETS_DIR` (or `.cache/ocr-assets/`) are staged:
//! - 100% sign-strict Riven accuracy across all 8 Riven fixtures (preserving `+`/`-` curse signs)
//! - >= 85% raw AND 100% catalog-resolved Relic Rewards accuracy across all 14 full-screen slots
//! - 100% Relic Era classification accuracy across all 5 eras.

use std::path::PathBuf;

use serde::Deserialize;
use warmon_ocr::{
    OnnxOcrPipeline, RgbImageBuf, RivenCropMode, classify_relic_era, extract_reward_title_strips,
    norm_reward_alnum, norm_riven_strict, resolve_reward_catalog,
};

#[derive(Deserialize)]
struct OcrFixtureManifest {
    pii_sanitized: bool,
    relic_rewards: Vec<RewardCase>,
    riven_cards: Vec<RivenCase>,
    relic_picker_era: Vec<EraCase>,
}

#[derive(Deserialize)]
struct RewardCase {
    file: String,
    expected: Vec<String>,
}

#[derive(Deserialize)]
struct RivenCase {
    file: String,
    crop_mode: RivenCropMode,
    expected_tokens: Vec<String>,
}

#[derive(Deserialize)]
struct EraCase {
    header_text: String,
    expected_era: String,
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn resolve_ort_paths() -> Option<(PathBuf, PathBuf)> {
    let root = workspace_root();
    let assets_dir = std::env::var_os("WARMON_OCR_ASSETS_DIR")
        .map_or_else(|| root.join(".cache/ocr-assets"), PathBuf::from);
    let dylib = std::env::var_os("ORT_DYLIB_PATH").map_or_else(
        || {
            if cfg!(windows) {
                assets_dir.join("ort/onnxruntime.dll")
            } else {
                assets_dir.join("ort/libonnxruntime.so")
            }
        },
        PathBuf::from,
    );
    if dylib.exists()
        && assets_dir
            .join("models/en_PP-OCRv4_mobile_rec.onnx")
            .exists()
    {
        Some((dylib, assets_dir))
    } else {
        None
    }
}

#[test]
fn ocr_golden_accuracy_gate_real_ort() {
    let root = workspace_root();
    let fixtures_dir = root.join("tests/fixtures/ocr");
    let manifest: OcrFixtureManifest = serde_json::from_str(
        &std::fs::read_to_string(fixtures_dir.join("manifest.json")).expect("read manifest"),
    )
    .expect("parse manifest");
    assert!(manifest.pii_sanitized, "OCR fixtures must be PII-sanitized");

    // 1. Relic Era gate (100%).
    for era in &manifest.relic_picker_era {
        assert_eq!(
            classify_relic_era(&era.header_text),
            Some(era.expected_era.as_str()),
            "era classification failed for {:?}",
            era.header_text
        );
    }

    let Some((dylib, assets_dir)) = resolve_ort_paths() else {
        // When run via `cargo xtask test-ocr`, ORT_DYLIB_PATH is ALWAYS set and verified!
        assert!(
            std::env::var_os("ORT_DYLIB_PATH").is_none(),
            "ORT_DYLIB_PATH was set but OCR assets were missing"
        );
        eprintln!("[ocr_golden] Skipping real ORT inference (assets not staged).");
        return;
    };

    let pipeline =
        OnnxOcrPipeline::load_from_dir(&dylib, &assets_dir).expect("load Apache-2.0 ONNX pipeline");
    assert_eq!(
        pipeline.recognizer_classes(),
        97,
        "en_PP-OCRv4_mobile_rec must probe 97 classes (95 chars + blank + trailing space)"
    );

    // 2. Relic Rewards gate (>= 85% raw, 100% catalog-resolved).
    let mut catalog: Vec<String> = manifest
        .relic_rewards
        .iter()
        .flat_map(|c| c.expected.iter().cloned())
        .collect();
    // Add realistic distractors to prove fuzzy matching genuinely discriminates.
    catalog.extend([
        "Ash Prime Systems Blueprint".to_owned(),
        "Loki Prime Chassis Blueprint".to_owned(),
        "Forma Blueprint".to_owned(),
        "Braton Prime Receiver".to_owned(),
        "Orthos Prime Handle".to_owned(),
        "Lex Prime Barrel".to_owned(),
    ]);
    catalog.sort();
    catalog.dedup();

    let mut total_slots = 0usize;
    let mut raw_exact = 0usize;
    let mut resolved_exact = 0usize;

    for case in &manifest.relic_rewards {
        let img = RgbImageBuf::load_png(&fixtures_dir.join(&case.file)).expect("load reward png");
        let strips = extract_reward_title_strips(&img, case.expected.len());
        for (strip, expected) in strips.iter().zip(case.expected.iter()) {
            total_slots += 1;
            let raw = pipeline.ocr_reward_strip(strip).expect("ocr reward strip");
            if norm_reward_alnum(&raw) == norm_reward_alnum(expected) {
                raw_exact += 1;
            }
            let resolved = resolve_reward_catalog(&raw, &catalog);
            let matched = resolved
                .as_ref()
                .is_some_and(|m| m.matched_name == *expected);
            if matched {
                resolved_exact += 1;
            }
            println!(
                "[ocr_golden][reward] file={} expected={expected:?} raw={raw:?} resolved={:?}",
                case.file,
                resolved.map(|m| (m.matched_name, m.score))
            );
        }
    }
    let raw_pct = (raw_exact as f64 / total_slots.max(1) as f64) * 100.0;
    let resolved_pct = (resolved_exact as f64 / total_slots.max(1) as f64) * 100.0;
    println!(
        "[ocr_golden] Relic Rewards: raw={raw_exact}/{total_slots} ({raw_pct:.1}%), resolved={resolved_exact}/{total_slots} ({resolved_pct:.1}%)"
    );
    assert!(
        raw_pct >= 85.0,
        "Relic Rewards raw accuracy {raw_pct:.1}% fell below 85% floor"
    );
    assert_eq!(
        resolved_exact, total_slots,
        "Relic Rewards catalog-resolved accuracy must be 100%"
    );

    // 3. Sign-strict Riven gate (100% token accuracy including `-` curses!).
    let mut total_tokens = 0usize;
    let mut matched_tokens = 0usize;
    for case in &manifest.riven_cards {
        let img = RgbImageBuf::load_png(&fixtures_dir.join(&case.file)).expect("load riven png");
        let lines = pipeline
            .ocr_riven_card(&img, case.crop_mode)
            .expect("ocr riven card");
        let joined = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" | ");
        let norm_rec = norm_riven_strict(&joined);
        for tok in &case.expected_tokens {
            total_tokens += 1;
            let nt = norm_riven_strict(tok);
            if norm_rec.contains(&nt) {
                matched_tokens += 1;
            } else {
                eprintln!(
                    "[ocr_golden][riven][MISS] file={} missing={tok:?} in joined={joined:?}",
                    case.file
                );
            }
        }
        println!("[ocr_golden][riven] file={} => {joined}", case.file);
    }
    println!("[ocr_golden] Riven sign-strict tokens: {matched_tokens}/{total_tokens}");
    assert_eq!(
        matched_tokens, total_tokens,
        "Riven sign-strict accuracy MUST be 100% ({matched_tokens}/{total_tokens})"
    );
}
