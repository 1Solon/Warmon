//! Apache-2.0 ONNX OCR pipeline, frame preprocessing, layout detection, and catalog fuzzy matching.

use serde::{Deserialize, Serialize};
use thiserror::Error;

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
}
