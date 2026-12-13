//! Apache-2.0 ONNX OCR pipeline, frame preprocessing, layout detection, and catalog fuzzy matching.

pub mod matcher;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod preprocess;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use matcher::{
    FuzzyCatalogMatch, classify_relic_era, clean_reward_text, levenshtein, norm_reward_alnum,
    norm_riven_strict, resolve_reward_catalog,
};
#[cfg(feature = "onnx")]
pub use onnx::{ChannelOrder, DbNetDetector, OnnxOcrPipeline, PaddleRecognizer, init_ort_dynamic};
pub use preprocess::{
    Box2D, RgbImageBuf, crop_riven_roll_stat_area, crop_riven_small_ui_card,
    detect_reward_rows_projection, extract_relic_era_header_strip, extract_reward_title_strips,
    otsu_binarize_rgb, reward_strip_target_width, stat_crop_upscale_factor,
};

/// Raw RGBA8 image buffer passed into `warmon-ocr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFrame {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA8 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl ImageFrame {
    pub fn expected_byte_len(width: u32, height: u32) -> usize {
        (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    }

    pub fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.rgba.len() == Self::expected_byte_len(self.width, self.height)
    }
}

/// Crop geometry hint for Riven card OCR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RivenCropMode {
    StatCrop,
    RollCrop,
    SmallUiFullCard,
}

/// Recognized text line with bounding box and confidence score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// OCR subsystem error type.
#[derive(Debug, Error)]
pub enum OcrError {
    #[error("invalid image frame dimensions or buffer length")]
    InvalidFrame,
    #[error("ocr engine unavailable: {0}")]
    EngineUnavailable(String),
    #[error("inference error: {0}")]
    Inference(String),
}

/// Seam between ONNX Runtime inference (`ort`) and deterministic headless test fakes.
pub trait ModelInference: Send + Sync {
    fn detect_and_recognize(&self, frame: &ImageFrame) -> Result<Vec<OcrLine>, OcrError>;
}

/// Seam between OS-native OCR (Windows WinRT `OcrEngine`, Linux no-op) and test fakes.
pub trait PlatformOcr: Send + Sync {
    fn recognize(&self, frame: &ImageFrame) -> Result<Vec<OcrLine>, OcrError>;
    fn is_available(&self) -> bool;
}

/// Resolved Relic reward slot combining optional WinRT + ONNX ensemble + catalog fuzzy resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelicRewardSlot {
    pub slot_index: usize,
    pub raw_text: String,
    pub resolved_name: Option<String>,
    pub confidence: f32,
}

/// Ensemble helper: prefers the higher-scoring catalog match across OS-native OCR (WinRT) and ONNX.
pub fn ensemble_resolve_reward(
    slot_index: usize,
    winrt_text: Option<&str>,
    onnx_text: Option<&str>,
    catalog_names: &[String],
) -> RelicRewardSlot {
    let winrt_match = winrt_text.and_then(|t| resolve_reward_catalog(t, catalog_names));
    let onnx_match = onnx_text.and_then(|t| resolve_reward_catalog(t, catalog_names));

    match (winrt_match, onnx_match) {
        (Some(w), Some(o)) if w.score >= o.score => RelicRewardSlot {
            slot_index,
            raw_text: winrt_text.unwrap_or_default().to_owned(),
            resolved_name: Some(w.matched_name),
            confidence: w.score,
        },
        (_, Some(o)) => RelicRewardSlot {
            slot_index,
            raw_text: onnx_text.unwrap_or_default().to_owned(),
            resolved_name: Some(o.matched_name),
            confidence: o.score,
        },
        (Some(w), None) => RelicRewardSlot {
            slot_index,
            raw_text: winrt_text.unwrap_or_default().to_owned(),
            resolved_name: Some(w.matched_name),
            confidence: w.score,
        },
        (None, None) => RelicRewardSlot {
            slot_index,
            raw_text: onnx_text.or(winrt_text).unwrap_or_default().to_owned(),
            resolved_name: None,
            confidence: 0.0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_frame_validates_byte_length() {
        let valid = ImageFrame {
            width: 2,
            height: 2,
            rgba: vec![0u8; 16],
        };
        assert!(valid.is_valid());

        let invalid = ImageFrame {
            width: 2,
            height: 2,
            rgba: vec![0u8; 12],
        };
        assert!(!invalid.is_valid());
    }

    #[test]
    fn fuzzy_matcher_and_relic_era_classifier_work() {
        let catalog = vec![
            "Khora Prime Systems Blueprint".to_owned(),
            "Fang Prime Handle".to_owned(),
            "2 X Forma Blueprint".to_owned(),
            "Vadarya Prime Barrel".to_owned(),
        ];
        let slot =
            ensemble_resolve_reward(0, None, Some("Khora Prime Systerns Blueprint"), &catalog);
        assert_eq!(
            slot.resolved_name.as_deref(),
            Some("Khora Prime Systems Blueprint")
        );
        assert!(slot.confidence > 0.85);
        assert_eq!(classify_relic_era("MESO VOID FISSURE"), Some("Meso"));
        assert_eq!(classify_relic_era("REQUIEM RELICS"), Some("Requiem"));
        assert_eq!(
            norm_riven_strict("-90,9% Projectile Speed"),
            "-90.9%projectilespeed"
        );
    }
}
