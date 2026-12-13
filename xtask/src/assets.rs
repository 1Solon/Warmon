//! SHA-256-verified OCR model and CPU ONNX Runtime asset fetching & test runner.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const ORT_VERSION: &str = "1.24.3";

struct RemoteAsset {
    rel_path: &'static str,
    url: &'static str,
    sha256: &'static str,
    license: &'static str,
}

const MODEL_ASSETS: &[RemoteAsset] = &[
    RemoteAsset {
        rel_path: "models/en_PP-OCRv3_det_infer.onnx",
        url: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/en_PP-OCRv3_det_infer.onnx",
        sha256: "f139598bc2af4e4b6fe98dec11574e30edfdd91fc94ac1425c18ace3bd5a866b",
        license: "Apache-2.0",
    },
    RemoteAsset {
        rel_path: "models/en_PP-OCRv4_mobile_rec.onnx",
        url: "https://huggingface.co/tobiichioriguchi/en_PP-OCRv4_mobile_rec_onnx/resolve/main/inference.onnx",
        sha256: "75e3265c26f9685818aaf0a41d380c888d3692810d8a15ffd4f1576de809dd58",
        license: "Apache-2.0",
    },
    RemoteAsset {
        rel_path: "models/en_PP-OCRv4_mobile_rec.yml",
        url: "https://huggingface.co/tobiichioriguchi/en_PP-OCRv4_mobile_rec_onnx/resolve/main/inference.yml",
        sha256: "5f6b19b6b09b6b6f7924de6c25076d0b3528b6f641e64d4f12e6e6207ec33200",
        license: "Apache-2.0",
    },
];

const WIN_ORT_ZIP_URL: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.24.3/onnxruntime-win-x64-1.24.3.zip";
const WIN_ORT_DLL_SHA256: &str = "6cd66092dbc72d681ed2c240c08ac6adc9a5dc86d6fe96fd46c47d1f8ed57c70";
const WIN_ORT_SHARED_DLL_SHA256: &str =
    "9fda3af3f1b043c94e44686a3daea489212de9f2db1833775d91f12a97b307c2";

const LINUX_ORT_TGZ_URL: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.24.3/onnxruntime-linux-x64-1.24.3.tgz";
const LINUX_ORT_TGZ_SHA256: &str =
    "4c436a280d650f8bf32c921a2bf4de7c42cc32884c51c90e47de991708bbb5a4";
const LINUX_ORT_SO_SHA256: &str =
    "bc33abfd6154771fe4cb4268d8a8323ce86ab5ee3e110f87f36d26eb1126079c";

const ALLOWED_LICENSES: &[&str] = &["Apache-2.0", "MIT"];

#[derive(Debug, Serialize, Deserialize)]
pub struct StagedAssetEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub license: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OcrAssetManifest {
    pub ort_version: String,
    pub target_os: String,
    pub assets: Vec<StagedAssetEntry>,
}

pub fn ocr_cache_dir(root: &Path) -> PathBuf {
    root.join(".cache").join("ocr-assets")
}

pub fn fetch_ocr_assets(root: &Path) -> Result<()> {
    let base = ocr_cache_dir(root);
    fs::create_dir_all(base.join("models"))?;
    fs::create_dir_all(base.join("ort"))?;

    let client = reqwest::blocking::Client::builder()
        .user_agent("WarMon-xtask/0.1.0 (+https://github.com/warmon-app/warmon)")
        .build()?;

    let mut entries = Vec::new();

    for asset in MODEL_ASSETS {
        ensure_permissive_license(asset.license)?;
        let dest = base.join(asset.rel_path);
        if dest.exists() && sha256_file(&dest)? == asset.sha256 {
            println!(
                "[xtask] [ok]   {} (cached, SHA-256 verified)",
                asset.rel_path
            );
        } else {
            println!("[xtask] [get]  {}", asset.url);
            download_and_verify(&client, asset.url, &dest, asset.sha256)?;
        }
        entries.push(StagedAssetEntry {
            path: asset.rel_path.to_owned(),
            sha256: asset.sha256.to_owned(),
            bytes: fs::metadata(&dest)?.len(),
            license: asset.license.to_owned(),
        });
    }

    if cfg!(windows) {
        fetch_windows_ort(&client, &base, &mut entries)?;
    } else {
        fetch_linux_ort(&client, &base, &mut entries)?;
    }

    let manifest = OcrAssetManifest {
        ort_version: ORT_VERSION.to_owned(),
        target_os: std::env::consts::OS.to_owned(),
        assets: entries,
    };
    let manifest_path = base.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
    println!(
        "[xtask] OCR assets staged and verified at {}",
        base.display()
    );
    Ok(())
}

pub fn verify_ocr_assets(root: &Path) -> Result<()> {
    let base = ocr_cache_dir(root);
    let manifest_path = base.join("manifest.json");
    if !manifest_path.exists() {
        bail!(
            "OCR asset manifest missing at {} — run `cargo xtask fetch-ocr-assets`",
            manifest_path.display()
        );
    }
    let manifest: OcrAssetManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    for entry in &manifest.assets {
        ensure_permissive_license(&entry.license)?;
        let path = base.join(&entry.path);
        if !path.exists() {
            bail!("missing staged OCR asset: {}", path.display());
        }
        let actual = sha256_file(&path)?;
        if actual != entry.sha256 {
            bail!(
                "SHA-256 mismatch for {}: expected {}, got {actual}",
                entry.path,
                entry.sha256
            );
        }
    }
    Ok(())
}

pub fn run_test_ocr(root: &Path) -> Result<()> {
    verify_ocr_assets(root)?;
    let base = ocr_cache_dir(root);
    let dylib = if cfg!(windows) {
        base.join("ort").join("onnxruntime.dll")
    } else {
        base.join("ort").join("libonnxruntime.so")
    };
    let status = Command::new("cargo")
        .current_dir(root)
        .env("ORT_DYLIB_PATH", &dylib)
        .env("WARMON_OCR_ASSETS_DIR", &base)
        .args(["test", "-p", "warmon-ocr", "--", "--nocapture"])
        .status()
        .context("failed to invoke `cargo test -p warmon-ocr`")?;
    if !status.success() {
        bail!("`cargo xtask test-ocr` failed with {status}");
    }
    Ok(())
}

fn fetch_windows_ort(
    client: &reqwest::blocking::Client,
    base: &Path,
    entries: &mut Vec<StagedAssetEntry>,
) -> Result<()> {
    let dll = base.join("ort/onnxruntime.dll");
    let shared = base.join("ort/onnxruntime_providers_shared.dll");
    let cached = dll.exists()
        && shared.exists()
        && sha256_file(&dll)? == WIN_ORT_DLL_SHA256
        && sha256_file(&shared)? == WIN_ORT_SHARED_DLL_SHA256;

    if cached {
        println!("[xtask] [ok]   ort/onnxruntime.dll (cached, SHA-256 verified)");
    } else {
        println!("[xtask] [get]  {WIN_ORT_ZIP_URL}");
        let zip_tmp = base.join("ort/ort-win.zip.tmp");
        download_raw(client, WIN_ORT_ZIP_URL, &zip_tmp)?;
        let file = File::open(&zip_tmp)?;
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut item = archive.by_index(i)?;
            let name = item.name()?.into_owned();
            if name.ends_with("/lib/onnxruntime.dll") {
                let mut out = File::create(&dll)?;
                io::copy(&mut item, &mut out)?;
            } else if name.ends_with("/lib/onnxruntime_providers_shared.dll") {
                let mut out = File::create(&shared)?;
                io::copy(&mut item, &mut out)?;
            }
        }
        let _ = fs::remove_file(&zip_tmp);
        verify_exact_sha256(&dll, WIN_ORT_DLL_SHA256)?;
        verify_exact_sha256(&shared, WIN_ORT_SHARED_DLL_SHA256)?;
    }

    entries.push(StagedAssetEntry {
        path: "ort/onnxruntime.dll".to_owned(),
        sha256: WIN_ORT_DLL_SHA256.to_owned(),
        bytes: fs::metadata(&dll)?.len(),
        license: "MIT".to_owned(),
    });
    entries.push(StagedAssetEntry {
        path: "ort/onnxruntime_providers_shared.dll".to_owned(),
        sha256: WIN_ORT_SHARED_DLL_SHA256.to_owned(),
        bytes: fs::metadata(&shared)?.len(),
        license: "MIT".to_owned(),
    });
    Ok(())
}

fn fetch_linux_ort(
    client: &reqwest::blocking::Client,
    base: &Path,
    entries: &mut Vec<StagedAssetEntry>,
) -> Result<()> {
    let versioned_so = base.join(format!("ort/libonnxruntime.so.{ORT_VERSION}"));
    let unversioned_so = base.join("ort/libonnxruntime.so");
    let cached = versioned_so.exists()
        && unversioned_so.exists()
        && sha256_file(&versioned_so)? == LINUX_ORT_SO_SHA256
        && sha256_file(&unversioned_so)? == LINUX_ORT_SO_SHA256;

    if cached {
        println!("[xtask] [ok]   ort/libonnxruntime.so (cached, SHA-256 verified)");
    } else {
        println!("[xtask] [get]  {LINUX_ORT_TGZ_URL}");
        let tgz_tmp = base.join("ort/ort-linux.tgz.tmp");
        download_and_verify(client, LINUX_ORT_TGZ_URL, &tgz_tmp, LINUX_ORT_TGZ_SHA256)?;
        let file = File::open(&tgz_tmp)?;
        let gz = GzDecoder::new(file);
        let mut archive = tar::Archive::new(gz);
        for entry in archive.entries()? {
            let mut item = entry?;
            let path = item.path()?.to_string_lossy().into_owned();
            if path.ends_with(&format!("/lib/libonnxruntime.so.{ORT_VERSION}")) {
                let mut out = File::create(&versioned_so)?;
                io::copy(&mut item, &mut out)?;
                break;
            }
        }
        let _ = fs::remove_file(&tgz_tmp);
        verify_exact_sha256(&versioned_so, LINUX_ORT_SO_SHA256)?;
        fs::copy(&versioned_so, &unversioned_so)?;
    }

    entries.push(StagedAssetEntry {
        path: format!("ort/libonnxruntime.so.{ORT_VERSION}"),
        sha256: LINUX_ORT_SO_SHA256.to_owned(),
        bytes: fs::metadata(&versioned_so)?.len(),
        license: "MIT".to_owned(),
    });
    entries.push(StagedAssetEntry {
        path: "ort/libonnxruntime.so".to_owned(),
        sha256: LINUX_ORT_SO_SHA256.to_owned(),
        bytes: fs::metadata(&unversioned_so)?.len(),
        license: "MIT".to_owned(),
    });
    Ok(())
}

fn ensure_permissive_license(license: &str) -> Result<()> {
    if !ALLOWED_LICENSES.contains(&license) {
        bail!("disallowed OCR asset license `{license}`; only {ALLOWED_LICENSES:?} permitted");
    }
    Ok(())
}

fn download_raw(client: &reqwest::blocking::Client, url: &str, dest: &Path) -> Result<()> {
    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url} failed"))?
        .error_for_status()
        .with_context(|| format!("non-2xx response from {url}"))?;
    let mut tmp = File::create(dest)?;
    io::copy(&mut resp, &mut tmp)?;
    Ok(())
}

fn download_and_verify(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
    expected_sha256: &str,
) -> Result<()> {
    let tmp = dest.with_extension("part");
    download_raw(client, url, &tmp)?;
    verify_exact_sha256(&tmp, expected_sha256)?;
    fs::rename(&tmp, dest)?;
    Ok(())
}

fn verify_exact_sha256(path: &Path, expected: &str) -> Result<()> {
    let actual = sha256_file(path)?;
    if actual != expected {
        bail!(
            "SHA-256 verification failed for {}: expected {expected}, got {actual}",
            path.display()
        );
    }
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}
