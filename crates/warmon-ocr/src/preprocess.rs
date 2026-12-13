//! Frame preprocessing, Otsu polarity-auto-inverted binarization, 16:9 aspect-corrected
//! Relic Reward title-strip extraction, and deterministic projection row splitters.

use std::path::Path;

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

use crate::{ImageFrame, OcrError};

#[derive(Debug, Clone)]
pub struct RgbImageBuf {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Box2D {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub score: f32,
}

impl RgbImageBuf {
    pub fn load_png(path: &Path) -> Result<Self, OcrError> {
        let img = image::open(path)
            .map_err(|e| OcrError::Inference(format!("open image {}: {e}", path.display())))?
            .to_rgb8();
        let (width, height) = img.dimensions();
        Ok(Self {
            width,
            height,
            data: img.into_raw(),
        })
    }

    pub fn from_rgba_frame(frame: &ImageFrame) -> Result<Self, OcrError> {
        if !frame.is_valid() {
            return Err(OcrError::InvalidFrame);
        }
        let mut data = Vec::with_capacity((frame.width * frame.height * 3) as usize);
        for px in frame.rgba.as_chunks::<4>().0 {
            data.push(px[0]);
            data.push(px[1]);
            data.push(px[2]);
        }
        Ok(Self {
            width: frame.width,
            height: frame.height,
            data,
        })
    }

    pub fn to_rgba_frame(&self) -> ImageFrame {
        let mut rgba = Vec::with_capacity((self.width * self.height * 4) as usize);
        for px in self.data.as_chunks::<3>().0 {
            rgba.push(px[0]);
            rgba.push(px[1]);
            rgba.push(px[2]);
            rgba.push(255);
        }
        ImageFrame {
            width: self.width,
            height: self.height,
            rgba,
        }
    }

    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Self {
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let cw = width.min(self.width.saturating_sub(x0));
        let ch = height.min(self.height.saturating_sub(y0));
        let mut out = Vec::with_capacity((cw * ch * 3) as usize);
        let stride = (self.width * 3) as usize;
        for row in y0..(y0 + ch) {
            let s = row as usize * stride + (x0 * 3) as usize;
            let e = s + (cw * 3) as usize;
            out.extend_from_slice(&self.data[s..e]);
        }
        Self {
            width: cw,
            height: ch,
            data: out,
        }
    }

    pub fn resize_fast(
        &self,
        dst_w: u32,
        dst_h: u32,
        filter: FilterType,
    ) -> Result<Self, OcrError> {
        let dst_w = dst_w.max(1);
        let dst_h = dst_h.max(1);
        if self.width == dst_w && self.height == dst_h {
            return Ok(self.clone());
        }
        let src = ImageRef::new(self.width, self.height, &self.data, PixelType::U8x3)
            .map_err(|e| OcrError::Inference(format!("fast_image_resize src: {e}")))?;
        let mut dst = Image::new(dst_w, dst_h, PixelType::U8x3);
        let mut resizer = Resizer::new();
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
        resizer
            .resize(&src, &mut dst, &options)
            .map_err(|e| OcrError::Inference(format!("fast_image_resize resize: {e}")))?;
        Ok(Self {
            width: dst_w,
            height: dst_h,
            data: dst.into_vec(),
        })
    }

    pub fn pixel_rgb(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let idx = ((y * self.width + x) * 3) as usize;
        (self.data[idx], self.data[idx + 1], self.data[idx + 2])
    }
}

/// Calibrated strip target width: `min(src_w * 3, 720)`.
pub fn reward_strip_target_width(src_w: u32) -> u32 {
    (src_w.saturating_mul(3)).clamp(1, 720)
}

/// Riven stat crop upscale factor (raises short `<320px` bands so curse lines survive).
pub fn stat_crop_upscale_factor(height: u32) -> u32 {
    if height == 0 {
        return 1;
    }
    320u32.div_ceil(height).clamp(1, 3)
}

/// Otsu binarization with polarity auto-inversion (`255` white background, `0` black ink).
pub fn otsu_binarize_rgb(img: &RgbImageBuf) -> Vec<u8> {
    let n = (img.width * img.height) as usize;
    if n == 0 {
        return Vec::new();
    }
    let mut gray = Vec::with_capacity(n);
    let mut min_g = 255u8;
    let mut max_g = 0u8;
    for px in img.data.as_chunks::<3>().0 {
        let l = ((77u32 * u32::from(px[0]) + 150u32 * u32::from(px[1]) + 29u32 * u32::from(px[2]))
            >> 8) as u8;
        min_g = min_g.min(l);
        max_g = max_g.max(l);
        gray.push(l);
    }

    let span = f32::from(max_g.saturating_sub(min_g));
    let mut hist = [0u64; 256];
    if span > 1.0 {
        for g in &mut gray {
            let norm = ((f32::from(*g - min_g) / span) * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            *g = norm;
            hist[usize::from(norm)] += 1;
        }
    } else {
        for &g in &gray {
            hist[usize::from(g)] += 1;
        }
    }

    let total = n as f64;
    let mut sum_total = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_total += (i as f64) * (c as f64);
    }
    let mut sum_b = 0.0f64;
    let mut w_b = 0.0f64;
    let mut max_var = -1.0f64;
    let mut threshold = 128u8;
    for (t, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b == 0.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0.0 {
            break;
        }
        sum_b += (t as f64) * (c as f64);
        let m_b = sum_b / w_b;
        let m_f = (sum_total - sum_b) / w_f;
        let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if between > max_var {
            max_var = between;
            threshold = t as u8;
        }
    }

    let mut dark_count = 0usize;
    let mut mono = vec![0u8; n];
    for (i, &g) in gray.iter().enumerate() {
        if g > threshold {
            mono[i] = 255;
        } else {
            mono[i] = 0;
            dark_count += 1;
        }
    }
    if dark_count * 2 > n {
        for p in &mut mono {
            *p = 255 - *p;
        }
    }
    mono
}

/// Horizontal ink projection row splitter for relic reward title strips (`0 = ink`, `255 = bg`).
pub fn detect_reward_rows_projection(mono: &[u8], w: u32, h: u32) -> Vec<(u32, u32)> {
    const ROW_GAP_TOLERANCE: u32 = 2;
    const MIN_LINE_HEIGHT: u32 = 10;
    const MAX_LINE_HEIGHT: u32 = 72;

    let min_ink = ((w as f32 * 0.015).floor() as usize).max(3);
    let mut row_ink = vec![0usize; h as usize];
    for y in 0..h {
        let row = &mono[(y * w) as usize..((y + 1) * w) as usize];
        row_ink[y as usize] = row.iter().fold(0usize, |acc, &p| acc + usize::from(p == 0));
    }

    let mut raw_bands: Vec<(u32, u32)> = Vec::new();
    let mut y = 0u32;
    while y < h {
        if row_ink[y as usize] >= min_ink {
            let start = y;
            let mut end = y;
            let mut gap = 0u32;
            y += 1;
            while y < h {
                if row_ink[y as usize] >= min_ink {
                    end = y;
                    gap = 0;
                } else {
                    gap += 1;
                    if gap > ROW_GAP_TOLERANCE {
                        break;
                    }
                }
                y += 1;
            }
            if end + 1 - start >= MIN_LINE_HEIGHT {
                raw_bands.push((start, end + 1));
            }
        } else {
            y += 1;
        }
    }

    let mut out = Vec::new();
    for (s, e) in raw_bands {
        let bh = e - s;
        if bh > MAX_LINE_HEIGHT {
            let peak = row_ink[s as usize..e as usize]
                .iter()
                .copied()
                .max()
                .unwrap_or(0);
            let lo = s + bh / 4;
            let hi = s + (bh * 3) / 4;
            let mut best_y = lo;
            let mut best_ink = usize::MAX;
            for yy in lo..hi {
                if row_ink[yy as usize] < best_ink {
                    best_ink = row_ink[yy as usize];
                    best_y = yy;
                }
            }
            if best_ink < (peak * 4) / 5 {
                if best_y - s >= MIN_LINE_HEIGHT {
                    out.push((s, best_y));
                }
                if e - best_y >= MIN_LINE_HEIGHT {
                    out.push((best_y, e));
                }
                continue;
            }
        }
        out.push((s, e));
    }
    if out.is_empty() && h > 0 {
        out.push((0, h));
    }
    out
}

/// Extract 16:9 aspect-corrected relic reward title strips from full screenshots (`1..=4` players).
pub fn extract_reward_title_strips(frame: &RgbImageBuf, player_count: usize) -> Vec<RgbImageBuf> {
    let fixed: &[(f64, f64, f64, f64)] = match player_count {
        1 => &[(0.439, 0.225, 0.122, 0.225)],
        2 => &[(0.3755, 0.225, 0.122, 0.225), (0.5025, 0.225, 0.122, 0.225)],
        3 => &[
            (0.312, 0.225, 0.122, 0.225),
            (0.439, 0.225, 0.122, 0.225),
            (0.566, 0.225, 0.122, 0.225),
        ],
        _ => &[
            (0.245, 0.225, 0.122, 0.225),
            (0.372, 0.225, 0.122, 0.225),
            (0.499, 0.225, 0.122, 0.225),
            (0.626, 0.225, 0.122, 0.225),
        ],
    };

    let fw = f64::from(frame.width);
    let fh = f64::from(frame.height);
    let ref_aspect = 16.0 / 9.0;
    let ref_w = fh * ref_aspect;
    let ref_h = fw / ref_aspect;
    let scale_x = if ref_w < fw { ref_w / fw } else { 1.0 };
    let scale_y = if ref_h < fh { ref_h / fh } else { 1.0 };

    let mut strips = Vec::with_capacity(fixed.len());
    for &(rx, ry, rw, rh) in fixed {
        let cx = 0.5 + (rx - 0.5) * scale_x;
        let cy = 0.5 + (ry - 0.5) * scale_y;
        let cw = rw * scale_x;
        let ch = rh * scale_y;

        let tx = (cx * fw).round().max(0.0) as u32;
        let ty = ((cy + 0.70 * ch) * fh).round().max(0.0) as u32;
        let tw = (cw * fw).round().max(1.0) as u32;
        let th = ((0.18 * ch) * fh).round().max(1.0) as u32;
        strips.push(frame.crop(tx, ty, tw, th));
    }
    strips
}

/// Crop rough roll-card image to its stat area.
pub fn crop_riven_roll_stat_area(rough: &RgbImageBuf) -> RgbImageBuf {
    let w = rough.width;
    let h = rough.height;
    if w < 50 || h < 50 {
        return rough.clone();
    }
    let expected_w = (f64::from(h) * (287.0 / 433.0)).floor() as u32;
    let trimmed = if f64::from(w) > f64::from(expected_w) * 1.1 {
        let keep_w = ((f64::from(expected_w) * 1.25).floor() as u32).min(w);
        let x1 = (w.saturating_sub(keep_w)) / 2;
        rough.crop(x1, 0, keep_w, h)
    } else {
        rough.clone()
    };
    let tw = trimmed.width;
    let th = trimmed.height;
    let sy0 = (f64::from(th) * 0.34).floor() as u32;
    let sy1 = (f64::from(th) * 0.84).floor() as u32;
    let sx0 = (f64::from(tw) * 0.08).floor() as u32;
    let sx1 = (f64::from(tw) * 0.92).floor() as u32;
    trimmed.crop(sx0, sy0, sx1.saturating_sub(sx0), sy1.saturating_sub(sy0))
}

/// Crop the centered card in a small-UI single-card capture.
pub fn crop_riven_small_ui_card(img: &RgbImageBuf) -> RgbImageBuf {
    let cx0 = (img.width as f32 * 0.40) as u32;
    let cw = (img.width as f32 * 0.20) as u32;
    let cy0 = (img.height as f32 * 0.16) as u32;
    let ch = (img.height as f32 * 0.36) as u32;
    img.crop(cx0, cy0, cw, ch)
}

/// Extract the top-left Void Fissure Relic Picker header strip used for Relic Era detection.
pub fn extract_relic_era_header_strip(frame: &RgbImageBuf) -> RgbImageBuf {
    let x = (frame.width as f32 * 0.04) as u32;
    let y = (frame.height as f32 * 0.04) as u32;
    let w = (frame.width as f32 * 0.36).max(16.0) as u32;
    let h = (frame.height as f32 * 0.12).max(16.0) as u32;
    frame.crop(x, y, w, h)
}
