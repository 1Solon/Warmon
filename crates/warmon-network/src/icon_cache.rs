//! Direct 3-tier `InternalPath` icon fetcher (`DE Public Export -> browse.wf -> WFCD CDN`)
//! with magic-byte format detection, content-addressed SHA-256 disk storage, and max-6 concurrency.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use image::ImageFormat;
use image::imageops::FilterType;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::NetworkError;
use crate::catalog_sync::WARMON_USER_AGENT;

/// Default 256 MiB disk LRU cap (`docs/spec/03-standalone-sync-and-wfm.md §4`).
pub const ICON_CACHE_MAX_BYTES: i64 = 256 * 1024 * 1024;
const MAX_CONCURRENT_ICON_DOWNLOADS: usize = 6;
/// Max cached item thumbnail dimension (`128×128` RGBA = `64 KiB` vs `512×512` = `1,024 KiB` —
/// 16× lower RAM/VRAM usage while remaining crisp at `68×68` CSS px up to 2× HiDPI).
pub const MAX_ICON_THUMB_DIM: u32 = 128;
/// Maximum HTTP response payload size accepted for a single icon download (8 MiB).
pub const MAX_ICON_HTTP_BYTES: usize = 8 * 1024 * 1024;
/// Maximum decoded source image dimension accepted before rejecting pixel allocation.
pub const MAX_ICON_RAW_DIM: u32 = 4096;

/// Verified official Warframe game UI icons (Currencies, Relic Tiers, HUD Navigation, Polarities,
/// and Open-World Cycles) sourced directly from Digital Extremes / `browse.wf` / official Warframe Wiki.
pub const OFFICIAL_WARFRAME_UI_ICONS: &[(&str, &str)] = &[
    // Currencies
    (
        "platinum",
        "https://wiki.warframe.com/w/Special:FilePath/Platinum64.png",
    ),
    (
        "ducats",
        "https://browse.wf/Lotus/Interface/Icons/StoreIcons/Currency/Ducat.png",
    ),
    (
        "credits",
        "https://wiki.warframe.com/w/Special:FilePath/Credits64.png",
    ),
    (
        "endo",
        "https://browse.wf/Lotus/Interface/Icons/StoreIcons/Currency/EndoIconRenderLarge.png",
    ),
    (
        "aya",
        "https://browse.wf/Lotus/Interface/Icons/StoreIcons/Currency/Aya.png",
    ),
    (
        "vitus",
        "https://wiki.warframe.com/w/Special:FilePath/VitusEssence64.png",
    ),
    (
        "forma",
        "https://wiki.warframe.com/w/Special:FilePath/Forma2.png",
    ),
    (
        "void_traces",
        "https://wiki.warframe.com/w/Special:FilePath/VoidTraces64.png",
    ),
    // Relic Tiers
    (
        "relic_lith",
        "https://browse.wf/Lotus/Interface/Icons/Relics/RelicLithA.png",
    ),
    (
        "relic_meso",
        "https://browse.wf/Lotus/Interface/Icons/Relics/RelicMesoA.png",
    ),
    (
        "relic_neo",
        "https://browse.wf/Lotus/Interface/Icons/Relics/RelicNeoA.png",
    ),
    (
        "relic_axi",
        "https://browse.wf/Lotus/Interface/Icons/Relics/RelicAxiA.png",
    ),
    (
        "relic_requiem",
        "https://browse.wf/Lotus/Interface/Icons/Relics/RelicImmortalA.png",
    ),
    (
        "relic_omnia",
        "https://wiki.warframe.com/w/Special:FilePath/IconProjectionOmni(xWhite).png",
    ),
    // Warframe HUD Navigation / Section Icons
    (
        "nav_inventory",
        "https://wiki.warframe.com/w/Special:FilePath/IconWarframe(xWhite).png",
    ),
    (
        "nav_mastery",
        "https://wiki.warframe.com/w/Special:FilePath/IconMasteryRank.png",
    ),
    (
        "nav_rivens",
        "https://wiki.warframe.com/w/Special:FilePath/RivenIcon64.png",
    ),
    (
        "nav_world",
        "https://wiki.warframe.com/w/Special:FilePath/NavigationSegment.png",
    ),
    (
        "nav_syndicates",
        "https://wiki.warframe.com/w/Special:FilePath/IconNeutralSyndicate(xWhite).png",
    ),
    (
        "nav_missions",
        "https://wiki.warframe.com/w/Special:FilePath/IconMissionMarkerAttack(xWhite).png",
    ),
    (
        "world_arbi",
        "https://wiki.warframe.com/w/Special:FilePath/IconArbitrationDrone(xWhite).png",
    ),
    // Polarities (crisp white HUD glyphs)
    (
        "pol_madurai",
        "https://wiki.warframe.com/w/Special:FilePath/Madurai_Pol(xWhite).png",
    ),
    (
        "pol_vazarin",
        "https://wiki.warframe.com/w/Special:FilePath/Vazarin_Pol(xWhite).png",
    ),
    (
        "pol_naramon",
        "https://wiki.warframe.com/w/Special:FilePath/Naramon_Pol(xWhite).png",
    ),
    (
        "pol_zenurik",
        "https://wiki.warframe.com/w/Special:FilePath/Zenurik_Pol(xWhite).png",
    ),
    (
        "pol_unairu",
        "https://wiki.warframe.com/w/Special:FilePath/Unairu_Pol(xWhite).png",
    ),
    (
        "pol_umbra",
        "https://wiki.warframe.com/w/Special:FilePath/Umbra_Pol(xWhite).png",
    ),
    // Planetary & Open-World Cycles
    (
        "world_earth",
        "https://wiki.warframe.com/w/Special:FilePath/Earth.png",
    ),
    (
        "world_cetus",
        "https://wiki.warframe.com/w/Special:FilePath/Cetus.png",
    ),
    (
        "world_vallis",
        "https://wiki.warframe.com/w/Special:FilePath/Orb_Vallis.png",
    ),
    (
        "world_cambion",
        "https://wiki.warframe.com/w/Special:FilePath/Cambion_Drift.png",
    ),
    (
        "world_duviri",
        "https://wiki.warframe.com/w/Special:FilePath/DuviriIcon.png",
    ),
    (
        "world_steel_path",
        "https://browse.wf/Lotus/Interface/Icons/StoreIcons/Currency/SteelEssence.png",
    ),
    (
        "world_railjack",
        "https://browse.wf/Lotus/Interface/Icons/StoreIcons/PlayerShip/Ships/RailjackShipA.png",
    ),
    (
        "world_fissure",
        "https://wiki.warframe.com/w/Special:FilePath/VoidTearIcon-(xWhite).png",
    ),
    (
        "world_invasion",
        "https://wiki.warframe.com/w/Special:FilePath/InvasionIcon(xWhite).png",
    ),
    (
        "world_sortie",
        "https://wiki.warframe.com/w/Special:FilePath/Sortie(xWhite).png",
    ),
    (
        "world_archon",
        "https://wiki.warframe.com/w/Special:FilePath/ArchonHunter(xWhite).png",
    ),
    (
        "world_nightwave",
        "https://wiki.warframe.com/w/Special:FilePath/IconNightwavePrestige(xWhite).png",
    ),
    (
        "world_holokey",
        "https://wiki.warframe.com/w/Special:FilePath/CorruptedHolokey.png",
    ),
    (
        "world_incarnon",
        "https://wiki.warframe.com/w/Special:FilePath/IncarnonIncarnonFormFiresWavesOfEnergyThatBounceOff(xWhite).png",
    ),
    (
        "syndicate_standing",
        "https://wiki.warframe.com/w/Special:FilePath/ReputationLarge(xWhite).png",
    ),
    // Official Warframe Foundry Category Tabs & Equipment Card Emblems
    (
        "cat_all",
        "https://wiki.warframe.com/w/Special:FilePath/IconInfinity(xWhite).png",
    ),
    (
        "cat_warframe",
        "https://wiki.warframe.com/w/Special:FilePath/IconCategoryWarframe(xWhite).png",
    ),
    (
        "cat_primary",
        "https://wiki.warframe.com/w/Special:FilePath/IconCategoryRifle(xWhite).png",
    ),
    (
        "cat_secondary",
        "https://wiki.warframe.com/w/Special:FilePath/IconCategoryPistol(xWhite).png",
    ),
    (
        "cat_melee",
        "https://wiki.warframe.com/w/Special:FilePath/IconCategoryMelee(xWhite).png",
    ),
    (
        "cat_modular",
        "https://wiki.warframe.com/w/Special:FilePath/IconCategoryModular(xWhite).png",
    ),
    (
        "cat_arch",
        "https://wiki.warframe.com/w/Special:FilePath/IconArchwing(xWhite).png",
    ),
    (
        "cat_companion",
        "https://wiki.warframe.com/w/Special:FilePath/IconSentinel(xWhite).png",
    ),
    (
        "foundry_blueprint",
        "https://wiki.warframe.com/w/Special:FilePath/Blueprint.png",
    ),
    (
        "foundry_mastered",
        "https://wiki.warframe.com/w/Special:FilePath/IconMastered(xWhite).png",
    ),
    (
        "foundry_vault",
        "https://wiki.warframe.com/w/Special:FilePath/IconVault(xWhite).png",
    ),
    (
        "foundry_resurgence",
        "https://wiki.warframe.com/w/Special:FilePath/IconVault(xWhite).png",
    ),
    (
        "foundry_helminth",
        "https://wiki.warframe.com/w/Special:FilePath/IconHelminth(xWhite).png",
    ),
    (
        "foundry_relic",
        "https://wiki.warframe.com/w/Special:FilePath/Relic.png",
    ),
    (
        "foundry_relic_gold",
        "https://wiki.warframe.com/w/Special:FilePath/Relic.png",
    ),
    (
        "foundry_crafted",
        "https://wiki.warframe.com/w/Special:FilePath/IconCrafted(xWhite).png",
    ),
    // Official Warframe Inventory Category Tabs (64px pure-white glyphs, Lanczos-scaled for crispness)
    (
        "inv_cat_mods_v2",
        "https://wiki.warframe.com/w/Special:FilePath/Equipment02ModsandcoresIcon(xWhite).png",
    ),
    (
        "inv_cat_arcanes_v2",
        "https://wiki.warframe.com/w/Special:FilePath/IconArcane(xWhite).png",
    ),
    (
        "inv_cat_misc_v2",
        "https://wiki.warframe.com/w/Special:FilePath/Equipment04ComponentsIcon(xWhite).png",
    ),
    (
        "inv_cat_sets_v2",
        "https://wiki.warframe.com/w/Special:FilePath/IconBundle(xWhite).png",
    ),
];

/// Optional RGB tint applied once at disk-cache write time for white-mask Warframe HUD glyphs.
fn ui_icon_tint(stem: &str) -> Option<[u8; 3]> {
    match stem {
        "foundry_mastered" | "foundry_resurgence" => Some([0xE5, 0xC7, 0x6B]),
        "foundry_vault" => Some([0xDC, 0xE2, 0xEE]),
        "foundry_helminth" => Some([0xE1, 0x5A, 0x64]),
        "foundry_relic_gold" => Some([0xFF, 0xD2, 0x4D]),
        _ => None,
    }
}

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

/// Downloaded and resized icon payload awaiting atomic publication alongside SQLite cache metadata.
#[derive(Debug, Clone)]
pub struct FetchedIconBytes {
    pub sha256: String,
    pub ext: &'static str,
    pub bytes: Vec<u8>,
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
        let Some(fetched) = self
            .fetch_icon_bytes_with_wfm(
                texture_location,
                browse_icon_path,
                wfcd_image_name,
                wfm_thumb_path,
            )
            .await?
        else {
            return Ok(None);
        };
        let final_path = cache_dir.join(format!("{}.{}", fetched.sha256, fetched.ext));
        let write_dir = cache_dir.to_path_buf();
        let write_path = final_path.clone();
        let write_sha = fetched.sha256.clone();
        let ext = fetched.ext;
        let byte_size = fetched.bytes.len() as i64;
        let final_bytes = fetched.bytes;
        let persisted = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            fs::create_dir_all(&write_dir)?;
            if !write_path.exists() {
                let tmp = write_dir.join(format!(".{write_sha}.{ext}.{}.tmp", std::process::id()));
                if let Err(err) = fs::write(&tmp, &final_bytes) {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
                if let Err(err) = fs::rename(&tmp, &write_path) {
                    let _ = fs::remove_file(&tmp);
                    if !write_path.exists() {
                        return Err(err);
                    }
                }
            }
            Ok(())
        })
        .await
        .is_ok_and(|r| r.is_ok());

        if !persisted {
            return Ok(None);
        }

        Ok(Some(FetchedIcon {
            sha256: fetched.sha256,
            ext,
            path: final_path,
            byte_size,
        }))
    }

    /// Download, validate, and resize an icon payload in memory so callers can coordinate disk
    /// publication atomically with SQLite reference counting and LRU eviction.
    pub async fn fetch_icon_bytes_with_wfm(
        &self,
        texture_location: Option<&str>,
        browse_icon_path: Option<&str>,
        wfcd_image_name: Option<&str>,
        wfm_thumb_path: Option<&str>,
    ) -> Result<Option<FetchedIconBytes>, NetworkError> {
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
            // Also try hash-stripped `browse.wf` mirror if DE CDN fails or hash rotated.
            let stripped = trimmed.split('!').next().unwrap_or(trimmed);
            if !stripped.is_empty() {
                candidates.push(format!(
                    "{}/{stripped}",
                    self.endpoints.browse_wf_base.trim_end_matches('/')
                ));
            }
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
            let Ok(bytes) = crate::read_response_bounded(resp, MAX_ICON_HTTP_BYTES, "icon").await
            else {
                continue;
            };
            let Some(raw_ext) = detect_image_ext(&bytes) else {
                continue;
            };
            if !image_dimensions_within_limit(&bytes, MAX_ICON_RAW_DIM) {
                continue;
            }

            // Downscale oversized `512×512` PNG textures to `<= 128×128` thumbnails off the
            // async runtime to cut decoded GPU/CPU texture memory by ~16×.
            let (final_bytes, ext): (Vec<u8>, &'static str) = if raw_ext == "png" {
                let Ok(processed) =
                    tokio::task::spawn_blocking(move || match downscale_png_if_oversized(&bytes) {
                        Some(resized) => resized,
                        None => bytes,
                    })
                    .await
                else {
                    continue;
                };
                (processed, "png")
            } else {
                (bytes, raw_ext)
            };

            let sha256 = hex::encode(Sha256::digest(&final_bytes));
            return Ok(Some(FetchedIconBytes {
                sha256,
                ext,
                bytes: final_bytes,
            }));
        }

        Ok(None)
    }

    /// Download and cache a direct UI icon URL into `cache_dir/<stem>.<ext>` (instant hit if
    /// already present on disk). Validates magic bytes strictly before writing atomically.
    pub async fn fetch_direct_url_cached(
        &self,
        cache_dir: &Path,
        stem: &str,
        url: &str,
    ) -> Option<PathBuf> {
        for ext in ["png", "webp", "jpg", "gif"] {
            let existing = cache_dir.join(format!("{stem}.{ext}"));
            if existing.exists() {
                return Some(existing);
            }
        }

        let _permit = self.semaphore.acquire().await.ok()?;
        let resp = self.http.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let bytes = crate::read_response_bounded(resp, MAX_ICON_HTTP_BYTES, "ui-icon")
            .await
            .ok()?;
        let ext = detect_image_ext(&bytes)?;
        if !image_dimensions_within_limit(&bytes, MAX_ICON_RAW_DIM) {
            return None;
        }
        let stem_owned = stem.to_owned();
        let cache_dir_owned = cache_dir.to_path_buf();
        let final_path = cache_dir.join(format!("{stem}.{ext}"));
        let final_path_clone = final_path.clone();
        let ok = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let mut final_bytes: Vec<u8> = if ext == "png"
                && let Some(rgb) = ui_icon_tint(&stem_owned)
            {
                tint_png_rgb(&bytes, rgb).unwrap_or(bytes)
            } else {
                bytes
            };
            // GPUI shrinks PNGs without smoothing; pre-scale oversized UI glyphs with Lanczos3 so
            // thin lines stay crisp at 14–28px without wasting texture memory on 512px originals.
            if ext == "png" {
                let max_dim = if stem_owned.starts_with("inv_cat_") {
                    48
                } else {
                    64
                };
                if let Some(scaled) = downscale_png_lanczos(&final_bytes, max_dim) {
                    final_bytes = scaled;
                }
            }
            fs::create_dir_all(&cache_dir_owned)?;
            if !final_path_clone.exists() {
                let tmp =
                    cache_dir_owned.join(format!(".{stem_owned}.{ext}.{}.tmp", std::process::id()));
                if let Err(err) = fs::write(&tmp, &final_bytes) {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
                if let Err(err) = fs::rename(&tmp, &final_path_clone) {
                    let _ = fs::remove_file(&tmp);
                    if !final_path_clone.exists() {
                        return Err(err);
                    }
                }
            }
            Ok(())
        })
        .await
        .is_ok_and(|r| r.is_ok());

        if ok { Some(final_path) } else { None }
    }
}

/// Inspect encoded image headers before decoding pixels so decompression bombs cannot exhaust memory.
fn image_dimensions_within_limit(bytes: &[u8], max_dim: u32) -> bool {
    let Ok(reader) = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format() else {
        return false;
    };
    let Ok((w, h)) = reader.into_dimensions() else {
        return false;
    };
    w > 0 && h > 0 && w <= max_dim && h <= max_dim
}

/// Multiply RGB channels of a white/grayscale Warframe HUD PNG mask by `rgb`, preserving alpha.
pub fn tint_png_rgb(png_bytes: &[u8], rgb: [u8; 3]) -> Option<Vec<u8>> {
    if !image_dimensions_within_limit(png_bytes, MAX_ICON_RAW_DIM) {
        return None;
    }
    let mut rgba = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .ok()?
        .to_rgba8();
    for px in rgba.pixels_mut() {
        px[0] = ((u16::from(px[0]) * u16::from(rgb[0])) / 255) as u8;
        px[1] = ((u16::from(px[1]) * u16::from(rgb[1])) / 255) as u8;
        px[2] = ((u16::from(px[2]) * u16::from(rgb[2])) / 255) as u8;
    }
    let mut out = Cursor::new(Vec::with_capacity(4 * 1024));
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut out, ImageFormat::Png)
        .ok()?;
    Some(out.into_inner())
}

/// If `png_bytes` decodes to a PNG larger than `max_dim` on either axis, downscale it with
/// Lanczos3 filtering so small HUD/category glyphs retain crisp lines in GPUI.
pub fn downscale_png_lanczos(png_bytes: &[u8], max_dim: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png).ok()?;
    if img.width() <= max_dim && img.height() <= max_dim {
        return None;
    }
    let resized = img.resize(max_dim, max_dim, FilterType::Lanczos3);
    let mut out = Cursor::new(Vec::with_capacity(4 * 1024));
    resized.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// If `png_bytes` decodes to a PNG larger than `MAX_ICON_THUMB_DIM` on either axis, downscale it
/// in aspect-ratio-preserving `Triangle` mode and re-encode as PNG. Returns `None` if already small
/// or if decoding fails.
pub fn downscale_png_if_oversized(png_bytes: &[u8]) -> Option<Vec<u8>> {
    if !image_dimensions_within_limit(png_bytes, MAX_ICON_RAW_DIM) {
        return None;
    }
    let img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png).ok()?;
    if img.width() <= MAX_ICON_THUMB_DIM && img.height() <= MAX_ICON_THUMB_DIM {
        return None;
    }
    let resized = img.resize(MAX_ICON_THUMB_DIM, MAX_ICON_THUMB_DIM, FilterType::Triangle);
    let mut out = Cursor::new(Vec::with_capacity(8 * 1024));
    resized.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Compact any pre-existing oversized (`> 128×128`) PNG thumbnails in `cache_dir` in-place
/// (atomic write + rename) so existing profiles immediately benefit from 16× lower texture memory.
pub fn compact_oversized_cached_icons(cache_dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut compacted = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("png") {
            continue;
        }
        // Quick heuristic: `128×128` PNGs are almost always < 18 KiB; skip tiny files without reading.
        if entry.metadata().is_ok_and(|m| m.len() < 16 * 1024) {
            continue;
        }
        let Ok(raw) = fs::read(&path) else {
            continue;
        };
        if let Some(resized) = downscale_png_if_oversized(&raw) {
            let tmp = path.with_extension("png.tmp");
            if fs::write(&tmp, &resized).is_ok() && fs::rename(&tmp, &path).is_ok() {
                compacted += 1;
            }
        }
    }
    compacted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_png_if_oversized_shrinks_512_to_128() {
        let big = image::RgbaImage::from_pixel(512, 512, image::Rgba([212, 168, 67, 255]));
        let mut raw = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(big)
            .write_to(&mut raw, ImageFormat::Png)
            .expect("encode 512");
        let resized_bytes = downscale_png_if_oversized(&raw.into_inner()).expect("should shrink");
        let decoded =
            image::load_from_memory_with_format(&resized_bytes, ImageFormat::Png).expect("decode");
        assert_eq!(decoded.width(), 128);
        assert_eq!(decoded.height(), 128);
        assert!(
            downscale_png_if_oversized(&resized_bytes).is_none(),
            "already 128x128 must not re-encode"
        );
    }

    #[test]
    fn tint_png_rgb_multiplies_channels_preserving_alpha() {
        let mask = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 180]));
        let mut raw = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(mask)
            .write_to(&mut raw, ImageFormat::Png)
            .expect("encode");
        let tinted = tint_png_rgb(&raw.into_inner(), [0xE5, 0xC7, 0x6B]).expect("tint");
        let decoded = image::load_from_memory_with_format(&tinted, ImageFormat::Png)
            .expect("decode")
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [0xE5, 0xC7, 0x6B, 180]);
    }
}
