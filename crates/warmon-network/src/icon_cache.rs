//! Direct 3-tier `InternalPath` icon fetcher (`DE Public Export -> browse.wf -> WFCD CDN`)
//! with magic-byte format detection, content-addressed SHA-256 disk storage, and max-6 concurrency.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::NetworkError;
use crate::catalog_sync::WARMON_USER_AGENT;

/// Default 256 MiB disk LRU cap (`docs/spec/03-standalone-sync-and-wfm.md §4`).
pub const ICON_CACHE_MAX_BYTES: i64 = 256 * 1024 * 1024;
const MAX_CONCURRENT_ICON_DOWNLOADS: usize = 6;

#[derive(Debug, Clone)]
pub struct IconCdnEndpoints {
    pub de_content_base: String,
    pub browse_wf_base: String,
    pub wfcd_img_base: String,
}

impl Default for IconCdnEndpoints {
    fn default() -> Self {
        Self {
            de_content_base: "https://content.warframe.com/PublicExport".to_owned(),
            browse_wf_base: "https://browse.wf".to_owned(),
            wfcd_img_base: "https://cdn.warframestat.us/img".to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FetchedIcon {
    pub sha256: String,
    pub ext: &'static str,
    pub path: PathBuf,
    pub byte_size: i64,
}

/// Detect image extension strictly from magic bytes (never trusting upstream file extensions).
pub fn detect_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Some("png");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.len() >= 3 && bytes[..3] == [0xFF, 0xD8, 0xFF] {
        return Some("jpg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF89a" || &bytes[..6] == b"GIF87a") {
        return Some("gif");
    }
    None
}

#[derive(Clone)]
pub struct IconFetcher {
    http: reqwest::Client,
    endpoints: IconCdnEndpoints,
    semaphore: Arc<Semaphore>,
}

impl IconFetcher {
    pub fn new(endpoints: IconCdnEndpoints) -> Result<Self, NetworkError> {
        let http = reqwest::Client::builder()
            .user_agent(WARMON_USER_AGENT)
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            endpoints,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_ICON_DOWNLOADS)),
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(IconCdnEndpoints::default())
    }

    /// Resolve and persist an icon across the 3-tier fallback chain into `cache_dir/<sha256>.<ext>`.
    pub async fn fetch_icon(
        &self,
        cache_dir: &Path,
        texture_location: Option<&str>,
        browse_icon_path: Option<&str>,
        wfcd_image_name: Option<&str>,
    ) -> Result<Option<FetchedIcon>, NetworkError> {
        self.fetch_icon_with_wfm(
            cache_dir,
            texture_location,
            browse_icon_path,
            wfcd_image_name,
            None,
        )
        .await
    }

    /// Resolve and persist an icon across DE Public Export, `browse.wf`, WFCD CDN, and
    /// `warframe.market/static/assets/` fallback into `cache_dir/<sha256>.<ext>`.
    pub async fn fetch_icon_with_wfm(
        &self,
        cache_dir: &Path,
        texture_location: Option<&str>,
        browse_icon_path: Option<&str>,
        wfcd_image_name: Option<&str>,
        wfm_thumb_path: Option<&str>,
    ) -> Result<Option<FetchedIcon>, NetworkError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| NetworkError::Upstream {
                status: 0,
                message: "icon semaphore closed".to_owned(),
            })?;

        let mut candidates = Vec::new();
        if let Some(tex) = texture_location.filter(|s| !s.is_empty()) {
            let trimmed = tex.trim_start_matches('/');
            candidates.push(format!(
                "{}/{trimmed}",
                self.endpoints.de_content_base.trim_end_matches('/')
            ));
        }
        if let Some(wfm) = wfm_thumb_path.filter(|s| !s.is_empty()) {
            let trimmed = wfm.trim_start_matches('/');
            candidates.push(format!("https://warframe.market/static/assets/{trimmed}"));
        }
        if let Some(bp) = browse_icon_path.filter(|s| !s.is_empty()) {
            let trimmed = bp.trim_start_matches('/');
            candidates.push(format!(
                "{}/{trimmed}",
                self.endpoints.browse_wf_base.trim_end_matches('/')
            ));
        }
        if let Some(img) = wfcd_image_name.filter(|s| !s.is_empty()) {
            let trimmed = img.trim_start_matches('/');
            candidates.push(format!(
                "{}/{trimmed}",
                self.endpoints.wfcd_img_base.trim_end_matches('/')
            ));
        }

        for url in candidates {
            let Ok(resp) = self.http.get(&url).send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(bytes) = resp.bytes().await else {
                continue;
            };
            let Some(ext) = detect_image_ext(&bytes) else {
                continue;
            };

            let sha256 = hex::encode(Sha256::digest(&bytes));
            let _ = fs::create_dir_all(cache_dir);
            let final_path = cache_dir.join(format!("{sha256}.{ext}"));
            if !final_path.exists() {
                let tmp = cache_dir.join(format!("{sha256}.{ext}.tmp"));
                if fs::write(&tmp, &bytes).is_ok() {
                    let _ = fs::rename(&tmp, &final_path);
                }
            }
            return Ok(Some(FetchedIcon {
                sha256,
                ext,
                path: final_path,
                byte_size: bytes.len() as i64,
            }));
        }

        Ok(None)
    }
}
