//! Apache-2.0 ONNX Runtime (`ort` `load-dynamic` + CPU EP) PaddleOCR pipeline:
//! - `en_PP-OCRv3_det_infer.onnx` DBNet detector (`unclip = 1.55`, `pad_x = 12 px`, `pad_y = 4 px`,
//!   horizontal row-merge preserving leading `-` curse signs)
//! - `en_PP-OCRv4_mobile_rec.onnx` 97-class recognizer (trailing-space vocab probe, width-sorted
//!   memory-budgeted chunking, trimmed line confidence)

use std::collections::VecDeque;
use std::path::Path;

use fast_image_resize::FilterType;
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;

use crate::matcher::clean_reward_text;
use crate::preprocess::{
    Box2D, RgbImageBuf, crop_riven_roll_stat_area, crop_riven_small_ui_card,
    detect_reward_rows_projection, otsu_binarize_rgb, reward_strip_target_width,
    stat_crop_upscale_factor,
};
use crate::{ImageFrame, ModelInference, OcrError, OcrLine, RivenCropMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelOrder {
    Rgb,
    Bgr,
}

/// Initialize `ort` via `load-dynamic` against an explicit official Microsoft CPU ORT shared library.
pub fn init_ort_dynamic(dylib_path: &Path) -> Result<Environment, OcrError> {
    if !dylib_path.exists() {
        return Err(OcrError::EngineUnavailable(format!(
            "onnxruntime library not found at {}",
            dylib_path.display()
        )));
    }
    let env = ort::init_from(dylib_path)
        .map_err(|e| OcrError::EngineUnavailable(format!("ort::init_from failed: {e}")))?
        .with_name("warmon-ocr")
        .build()
        .map_err(|e| OcrError::EngineUnavailable(format!("ort env build failed: {e}")))?;
    Ok(env)
}

fn recommended_intra_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    cores.saturating_sub(4).clamp(2, 4)
}

pub struct PaddleRecognizer {
    session: Session,
    dict: Vec<String>,
    input_name: String,
    output_name: String,
    channel_order: ChannelOrder,
}

impl PaddleRecognizer {
    pub fn load_en_v4(
        env: &Environment,
        model_path: &Path,
        yml_path: &Path,
        order: ChannelOrder,
    ) -> Result<Self, OcrError> {
        let raw = std::fs::read_to_string(yml_path).map_err(|e| {
            OcrError::EngineUnavailable(format!("read {}: {e}", yml_path.display()))
        })?;
        let mut dict = vec!["blank".to_owned()];
        let mut in_chars = false;
        for line in raw.lines() {
            if line.trim() == "character_dict:" {
                in_chars = true;
                continue;
            }
            if !in_chars {
                continue;
            }
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("- ") {
                dict.push(parse_yaml_scalar(rest));
            } else if !trimmed.is_empty() {
                break;
            }
        }
        if dict.len() < 50 {
            return Err(OcrError::EngineUnavailable(format!(
                "parsed too few characters from {}: {}",
                yml_path.display(),
                dict.len()
            )));
        }
        Self::build(env, model_path, dict, order)
    }

    fn build(
        env: &Environment,
        model_path: &Path,
        dict: Vec<String>,
        channel_order: ChannelOrder,
    ) -> Result<Self, OcrError> {
        let intra = recommended_intra_threads();
        let session = Session::builder(env)
            .map_err(|e| OcrError::EngineUnavailable(format!("Session::builder: {e}")))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_optimization_level: {e}")))?
            .with_intra_threads(intra)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_intra_threads: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_inter_threads: {e}")))?
            .commit_from_file(model_path)
            .map_err(|e| {
                OcrError::EngineUnavailable(format!(
                    "failed to load ONNX model {}: {e}",
                    model_path.display()
                ))
            })?;

        let input_name = session
            .inputs()
            .first()
            .ok_or_else(|| OcrError::EngineUnavailable("recognizer has no inputs".into()))?
            .name()
            .to_owned();
        let output_name = session
            .outputs()
            .first()
            .ok_or_else(|| OcrError::EngineUnavailable("recognizer has no outputs".into()))?
            .name()
            .to_owned();

        let mut rec = Self {
            session,
            dict,
            input_name,
            output_name,
            channel_order,
        };

        let blank = RgbImageBuf {
            width: 160,
            height: 48,
            data: vec![255u8; 160 * 48 * 3],
        };
        let vocab_dim = rec.warmup_and_probe_vocab(&blank)?;
        if rec.dict.len() + 1 == vocab_dim {
            rec.dict.push(" ".to_owned());
        }
        Ok(rec)
    }

    fn warmup_and_probe_vocab(&mut self, blank: &RgbImageBuf) -> Result<usize, OcrError> {
        let mut tensor = Array4::<f32>::zeros((1, 3, 48, 160));
        for y in 0..48 {
            for x in 0..160 {
                let p = (y * 160 + x) * 3;
                tensor[[0, 0, y, x]] = f32::from(blank.data[p]) / 127.5 - 1.0;
                tensor[[0, 1, y, x]] = f32::from(blank.data[p + 1]) / 127.5 - 1.0;
                tensor[[0, 2, y, x]] = f32::from(blank.data[p + 2]) / 127.5 - 1.0;
            }
        }
        let input_ref = TensorRef::from_array_view(tensor.view())
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input_ref])
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let out_val = &outputs[self.output_name.as_str()];
        let (shape, data) = out_val
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let (_, _, vocab_dim) = validate_recognizer_output_shape(shape, data.len(), 1)?;
        Ok(vocab_dim)
    }

    pub fn num_classes(&self) -> usize {
        self.dict.len()
    }

    /// Recognize a batch of raw RGB line crops using width-sorted memory-budgeted chunking.
    pub fn recognize_crops(
        &mut self,
        crops: &[RgbImageBuf],
    ) -> Result<Vec<(String, f32)>, OcrError> {
        const REC_H: u32 = 48;
        const MAX_CHUNK_ITEMS: usize = 6;
        const MAX_OUTPUT_BYTES: usize = 48 * 1024 * 1024;

        if crops.is_empty() {
            return Ok(Vec::new());
        }
        let num_classes = self.dict.len();

        let mut items: Vec<(usize, u32)> = crops
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let ratio = c.width as f32 / c.height.max(1) as f32;
                let rw = ((REC_H as f32 * ratio).ceil() as u32).max(16);
                (idx, rw)
            })
            .collect();
        items.sort_by_key(|&(_, rw)| rw);

        let mut results = vec![(String::new(), 0.0f32); crops.len()];
        let mut i = 0;
        while i < items.len() {
            let min_w = items[i].1;
            let mut chunk: Vec<(usize, u32)> = Vec::new();
            while i < items.len() && chunk.len() < MAX_CHUNK_ITEMS {
                let (idx, rw) = items[i];
                if !chunk.is_empty() && rw > min_w * 2 {
                    break;
                }
                let next_n = chunk.len() + 1;
                let max_w = rw.max(320);
                let est_bytes = next_n * ((max_w as usize).div_ceil(8)) * num_classes * 4;
                if est_bytes > MAX_OUTPUT_BYTES {
                    if chunk.is_empty() {
                        i += 1;
                    }
                    break;
                }
                chunk.push((idx, rw));
                i += 1;
            }
            if chunk.is_empty() {
                continue;
            }
            let chunk_res = self.run_chunk(crops, &chunk)?;
            for ((orig_idx, _), line) in chunk.into_iter().zip(chunk_res) {
                results[orig_idx] = line;
            }
        }
        Ok(results)
    }

    fn run_chunk(
        &mut self,
        crops: &[RgbImageBuf],
        chunk: &[(usize, u32)],
    ) -> Result<Vec<(String, f32)>, OcrError> {
        const REC_H: usize = 48;
        let batch = chunk.len();
        let max_w = chunk
            .iter()
            .map(|&(_, rw)| rw)
            .max()
            .unwrap_or(320)
            .max(320) as usize;
        let img_w = max_w.div_ceil(4) * 4;

        let mut tensor = Array4::<f32>::zeros((batch, 3, REC_H, img_w));
        for (b, &(orig_idx, rw)) in chunk.iter().enumerate() {
            let resized = crops[orig_idx].resize_fast(rw, REC_H as u32, FilterType::Bilinear)?;
            let rw_usize = resized.width as usize;
            for y in 0..REC_H {
                for x in 0..rw_usize {
                    let p = (y * rw_usize + x) * 3;
                    let r = f32::from(resized.data[p]) / 127.5 - 1.0;
                    let g = f32::from(resized.data[p + 1]) / 127.5 - 1.0;
                    let bl = f32::from(resized.data[p + 2]) / 127.5 - 1.0;
                    match self.channel_order {
                        ChannelOrder::Rgb => {
                            tensor[[b, 0, y, x]] = r;
                            tensor[[b, 1, y, x]] = g;
                            tensor[[b, 2, y, x]] = bl;
                        }
                        ChannelOrder::Bgr => {
                            tensor[[b, 0, y, x]] = bl;
                            tensor[[b, 1, y, x]] = g;
                            tensor[[b, 2, y, x]] = r;
                        }
                    }
                }
            }
        }

        let input_ref = TensorRef::from_array_view(tensor.view())
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input_ref])
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let out_val = &outputs[self.output_name.as_str()];
        let (shape, data) = out_val
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let (n_out, seq_len, vocab) = validate_recognizer_output_shape(shape, data.len(), batch)?;

        let mut lines = Vec::with_capacity(n_out);
        for b in 0..n_out {
            let mut chars: Vec<(String, f32)> = Vec::new();
            let mut prev_idx = 0usize;
            for t in 0..seq_len {
                let base = (b * seq_len + t) * vocab;
                let slice = &data[base..(base + vocab)];
                let mut best_idx = 0usize;
                let mut best_val = f32::NEG_INFINITY;
                for (c, &v) in slice.iter().enumerate() {
                    if v > best_val {
                        best_val = v;
                        best_idx = c;
                    }
                }
                if best_idx != 0
                    && best_idx != prev_idx
                    && let Some(tok) = self.dict.get(best_idx)
                {
                    chars.push((tok.clone(), best_val));
                }
                prev_idx = best_idx;
            }
            let text: String = chars.iter().map(|(s, _)| s.as_str()).collect();
            let conf = trimmed_line_confidence(&chars);
            lines.push((text.trim().to_owned(), conf));
        }
        Ok(lines)
    }
}

fn trimmed_line_confidence(chars: &[(String, f32)]) -> f32 {
    if chars.is_empty() {
        return 0.0;
    }
    let mut start = 0;
    let mut end = chars.len();
    while start < end && chars[start].0.trim().is_empty() {
        start += 1;
    }
    while end > start && chars[end - 1].0.trim().is_empty() {
        end -= 1;
    }
    if start >= end {
        return 0.0;
    }
    let mut sum = 0.0f32;
    let mut cnt = 0usize;
    let mut skipped_non_ascii = false;
    for (tok, conf) in &chars[start..end] {
        let is_non_ascii = !tok.is_ascii();
        if is_non_ascii && !skipped_non_ascii {
            skipped_non_ascii = true;
            continue;
        }
        sum += *conf;
        cnt += 1;
    }
    if cnt == 0 { 0.0 } else { sum / cnt as f32 }
}

fn parse_yaml_scalar(s: &str) -> String {
    let t = s.trim();
    if t == "''''" {
        return "'".to_owned();
    }
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        return t[1..t.len() - 1].replace("''", "'");
    }
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return t[1..t.len() - 1].to_owned();
    }
    t.to_owned()
}

/// Apache-2.0 PaddleOCR DBNet text detector (`en_PP-OCRv3_det_infer.onnx`).
pub struct DbNetDetector {
    session: Session,
    input_name: String,
    output_name: String,
}

impl DbNetDetector {
    pub fn load(env: &Environment, model_path: &Path) -> Result<Self, OcrError> {
        let intra = recommended_intra_threads();
        let session = Session::builder(env)
            .map_err(|e| OcrError::EngineUnavailable(format!("Session::builder: {e}")))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_optimization_level: {e}")))?
            .with_intra_threads(intra)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_intra_threads: {e}")))?
            .with_inter_threads(1)
            .map_err(|e| OcrError::EngineUnavailable(format!("with_inter_threads: {e}")))?
            .commit_from_file(model_path)
            .map_err(|e| {
                OcrError::EngineUnavailable(format!(
                    "failed to load DBNet {}: {e}",
                    model_path.display()
                ))
            })?;

        let input_name = session
            .inputs()
            .first()
            .ok_or_else(|| OcrError::EngineUnavailable("DBNet has no inputs".into()))?
            .name()
            .to_owned();
        let output_name = session
            .outputs()
            .first()
            .ok_or_else(|| OcrError::EngineUnavailable("DBNet has no outputs".into()))?
            .name()
            .to_owned();

        let mut det = Self {
            session,
            input_name,
            output_name,
        };
        let blank = RgbImageBuf {
            width: 320,
            height: 320,
            data: vec![0u8; 320 * 320 * 3],
        };
        let _ = det.detect_lines(&blank)?;
        Ok(det)
    }

    /// Run DBNet detection + connected-component unclip (`1.55`) + `pad_x = 12 px` / `pad_y = 4 px`
    /// + horizontal row-merge.
    pub fn detect_lines(&mut self, img: &RgbImageBuf) -> Result<Vec<Box2D>, OcrError> {
        const MAX_SIDE: f32 = 640.0;
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        const THRESH: f32 = 0.30;
        const BOX_THRESH: f32 = 0.50;

        let src_w = img.width;
        let src_h = img.height;
        if src_w < 16 || src_h < 16 {
            return Ok(Vec::new());
        }

        let max_dim = src_w.max(src_h) as f32;
        let ratio = if max_dim > MAX_SIDE {
            MAX_SIDE / max_dim
        } else {
            1.0
        };
        let det_w = ((((src_w as f32 * ratio) / 32.0).round() as u32).max(1)) * 32;
        let det_h = ((((src_h as f32 * ratio) / 32.0).round() as u32).max(1)) * 32;
        let resized = img.resize_fast(det_w, det_h, FilterType::Bilinear)?;

        let dw = det_w as usize;
        let dh = det_h as usize;
        let mut tensor = Array4::<f32>::zeros((1, 3, dh, dw));
        for y in 0..dh {
            for x in 0..dw {
                let p = (y * dw + x) * 3;
                let r = f32::from(resized.data[p]) / 255.0;
                let g = f32::from(resized.data[p + 1]) / 255.0;
                let b = f32::from(resized.data[p + 2]) / 255.0;
                tensor[[0, 0, y, x]] = (b - MEAN[0]) / STD[0];
                tensor[[0, 1, y, x]] = (g - MEAN[1]) / STD[1];
                tensor[[0, 2, y, x]] = (r - MEAN[2]) / STD[2];
            }
        }

        let input_ref = TensorRef::from_array_view(tensor.view())
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => input_ref])
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let out_val = &outputs[self.output_name.as_str()];
        let (shape, prob) = out_val
            .try_extract_tensor::<f32>()
            .map_err(|e| OcrError::Inference(e.to_string()))?;
        let (map_h, map_w) = validate_detector_output_shape(shape, prob.len())?;

        let mut visited = vec![false; map_w * map_h];
        let mut raw_boxes: Vec<Box2D> = Vec::new();
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
        let sx = src_w as f32 / map_w as f32;
        let sy = src_h as f32 / map_h as f32;

        for y in 0..map_h {
            for x in 0..map_w {
                let idx = y * map_w + x;
                if visited[idx] || prob[idx] < THRESH {
                    continue;
                }
                visited[idx] = true;
                queue.push_back((x, y));
                let (mut min_x, mut max_x) = (x, x);
                let (mut min_y, mut max_y) = (y, y);
                let mut sum_p = 0.0f32;
                let mut cnt = 0usize;
                while let Some((cx, cy)) = queue.pop_front() {
                    let cidx = cy * map_w + cx;
                    sum_p += prob[cidx];
                    cnt += 1;
                    min_x = min_x.min(cx);
                    max_x = max_x.max(cx);
                    min_y = min_y.min(cy);
                    max_y = max_y.max(cy);
                    for (dx, dy) in [(-1isize, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx as isize + dx;
                        let ny = cy as isize + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < map_w && (ny as usize) < map_h {
                            let nidx = ny as usize * map_w + nx as usize;
                            if !visited[nidx] && prob[nidx] >= THRESH {
                                visited[nidx] = true;
                                queue.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                let mean_p = sum_p / cnt.max(1) as f32;
                let bw = (max_x - min_x + 1) as f32;
                let bh = (max_y - min_y + 1) as f32;
                if cnt < 12 || mean_p < BOX_THRESH || bw < 4.0 || bh < 3.0 {
                    continue;
                }
                let unclip_d = (bw * bh * 1.55) / (2.0 * (bw + bh));
                let ex_x0 = ((min_x as f32 - unclip_d) * sx - 12.0).max(0.0);
                let ex_y0 = ((min_y as f32 - unclip_d * 0.75) * sy - 4.0).max(0.0);
                let ex_x1 = (((max_x + 1) as f32 + unclip_d) * sx + 12.0).min(src_w as f32);
                let ex_y1 = (((max_y + 1) as f32 + unclip_d * 0.75) * sy + 4.0).min(src_h as f32);
                let fx = ex_x0.floor() as u32;
                let fy = ex_y0.floor() as u32;
                let fw = (ex_x1.ceil() as u32).saturating_sub(fx);
                let fh = (ex_y1.ceil() as u32).saturating_sub(fy);
                if fw >= 14 && fh >= 8 {
                    raw_boxes.push(Box2D {
                        x: fx,
                        y: fy,
                        width: fw,
                        height: fh,
                        score: mean_p,
                    });
                }
            }
        }

        raw_boxes.sort_by_key(|b| (b.y, b.x));
        let mut merged: Vec<Box2D> = Vec::new();
        for b in raw_boxes {
            let b_cy = b.y as f32 + b.height as f32 * 0.5;
            if let Some(target) = merged.iter_mut().find(|m| {
                let m_cy = m.y as f32 + m.height as f32 * 0.5;
                let min_h = (m.height.min(b.height) as f32).max(1.0);
                let overlap_y = (m.y + m.height).min(b.y + b.height) as i32 - m.y.max(b.y) as i32;
                (b_cy - m_cy).abs() <= min_h * 0.55 || overlap_y as f32 >= min_h * 0.5
            }) {
                let nx0 = target.x.min(b.x);
                let ny0 = target.y.min(b.y);
                let nx1 = (target.x + target.width).max(b.x + b.width);
                let ny1 = (target.y + target.height).max(b.y + b.height);
                target.x = nx0;
                target.y = ny0;
                target.width = nx1 - nx0;
                target.height = ny1 - ny0;
                target.score = target.score.max(b.score);
            } else {
                merged.push(b);
            }
        }
        merged.sort_by_key(|b| b.y);
        Ok(merged)
    }
}

/// Complete Apache-2.0 ONNX OCR pipeline combining `en_PP-OCRv3_det` + `en_PP-OCRv4_mobile_rec`.
pub struct OnnxOcrPipeline {
    _env: Environment,
    det: std::sync::Mutex<DbNetDetector>,
    rec: std::sync::Mutex<PaddleRecognizer>,
}

impl OnnxOcrPipeline {
    pub fn load_from_dir(dylib_path: &Path, assets_dir: &Path) -> Result<Self, OcrError> {
        let env = init_ort_dynamic(dylib_path)?;
        let models_dir = assets_dir.join("models");
        let det = DbNetDetector::load(&env, &models_dir.join("en_PP-OCRv3_det_infer.onnx"))?;
        let rec = PaddleRecognizer::load_en_v4(
            &env,
            &models_dir.join("en_PP-OCRv4_mobile_rec.onnx"),
            &models_dir.join("en_PP-OCRv4_mobile_rec.yml"),
            ChannelOrder::Bgr,
        )?;
        Ok(Self {
            _env: env,
            det: std::sync::Mutex::new(det),
            rec: std::sync::Mutex::new(rec),
        })
    }

    pub fn recognizer_classes(&self) -> usize {
        self.rec.lock().map_or(0, |r| r.num_classes())
    }

    /// Recognize a single Relic reward title strip via Otsu projection row-splitting + `en_PP-OCRv4_mobile_rec`.
    pub fn ocr_reward_strip(&self, strip: &RgbImageBuf) -> Result<String, OcrError> {
        let target_w = reward_strip_target_width(strip.width);
        let target_h = ((f64::from(strip.height) * f64::from(target_w))
            / f64::from(strip.width.max(1)))
        .round() as u32;
        let upscaled = strip.resize_fast(target_w, target_h, FilterType::Lanczos3)?;
        let mono = otsu_binarize_rgb(&upscaled);
        let rows = detect_reward_rows_projection(&mono, upscaled.width, upscaled.height);
        let crops: Vec<RgbImageBuf> = rows
            .into_iter()
            .map(|(y0, y1)| {
                let py0 = y0.saturating_sub(4);
                let py1 = (y1 + 4).min(upscaled.height);
                upscaled.crop(0, py0, upscaled.width, py1 - py0)
            })
            .collect();
        let mut rec = self
            .rec
            .lock()
            .map_err(|_| OcrError::Inference("recognizer mutex poisoned".into()))?;
        let lines = rec.recognize_crops(&crops)?;
        let joined = lines
            .into_iter()
            .filter(|(_, conf)| *conf >= 0.55)
            .map(|(txt, _)| clean_reward_text(&txt))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(joined)
    }

    /// Recognize all stat lines on a Riven card crop via DBNet (`en_PP-OCRv3_det`) + `en_PP-OCRv4_mobile_rec`.
    pub fn ocr_riven_card(
        &self,
        img: &RgbImageBuf,
        mode: RivenCropMode,
    ) -> Result<Vec<OcrLine>, OcrError> {
        let cropped = match mode {
            RivenCropMode::StatCrop => img.clone(),
            RivenCropMode::RollCrop => crop_riven_roll_stat_area(img),
            RivenCropMode::SmallUiFullCard => crop_riven_small_ui_card(img),
        };
        let scale = stat_crop_upscale_factor(cropped.height);
        let scaled = if scale > 1 {
            cropped.resize_fast(
                cropped.width * scale,
                cropped.height * scale,
                FilterType::Lanczos3,
            )?
        } else {
            cropped
        };

        let boxes = {
            let mut det = self
                .det
                .lock()
                .map_err(|_| OcrError::Inference("detector mutex poisoned".into()))?;
            det.detect_lines(&scaled)?
        };
        let valid_boxes: Vec<Box2D> = boxes
            .into_iter()
            .filter(|b| b.width >= 14 && b.height >= 6)
            .collect();
        let crops: Vec<RgbImageBuf> = valid_boxes
            .iter()
            .map(|b| scaled.crop(b.x, b.y, b.width, b.height))
            .collect();
        let recognized = {
            let mut rec = self
                .rec
                .lock()
                .map_err(|_| OcrError::Inference("recognizer mutex poisoned".into()))?;
            rec.recognize_crops(&crops)?
        };
        Ok(valid_boxes
            .into_iter()
            .zip(recognized)
            .map(|(b, (text, confidence))| OcrLine {
                text,
                confidence,
                x: b.x,
                y: b.y,
                width: b.width,
                height: b.height,
            })
            .collect())
    }
}

impl ModelInference for OnnxOcrPipeline {
    fn detect_and_recognize(&self, frame: &ImageFrame) -> Result<Vec<OcrLine>, OcrError> {
        let rgb = RgbImageBuf::from_rgba_frame(frame)?;
        self.ocr_riven_card(&rgb, RivenCropMode::StatCrop)
    }
}

fn validate_recognizer_output_shape(
    shape: &[i64],
    data_len: usize,
    expected_batch: usize,
) -> Result<(usize, usize, usize), OcrError> {
    if shape.len() != 3 {
        return Err(OcrError::Inference(format!(
            "unexpected PaddleOCR output rank: {shape:?}"
        )));
    }
    let n_out = usize::try_from(shape[0])
        .map_err(|_| OcrError::Inference(format!("negative recognizer batch dim: {shape:?}")))?;
    let seq_len = usize::try_from(shape[1])
        .map_err(|_| OcrError::Inference(format!("negative recognizer seq dim: {shape:?}")))?;
    let vocab = usize::try_from(shape[2])
        .map_err(|_| OcrError::Inference(format!("negative recognizer vocab dim: {shape:?}")))?;
    if vocab == 0 {
        return Err(OcrError::Inference(format!(
            "invalid PaddleOCR zero vocab dimension: {shape:?}"
        )));
    }
    if n_out != expected_batch {
        return Err(OcrError::Inference(format!(
            "PaddleOCR batch mismatch: expected {expected_batch}, got {n_out} ({shape:?})"
        )));
    }
    let required = n_out
        .checked_mul(seq_len)
        .and_then(|v| v.checked_mul(vocab))
        .ok_or_else(|| OcrError::Inference(format!("PaddleOCR output size overflow: {shape:?}")))?;
    if data_len < required {
        return Err(OcrError::Inference(format!(
            "PaddleOCR output buffer truncated: len {data_len} < required {required} ({shape:?})"
        )));
    }
    Ok((n_out, seq_len, vocab))
}

fn validate_detector_output_shape(
    shape: &[i64],
    data_len: usize,
) -> Result<(usize, usize), OcrError> {
    if shape.len() < 2 || shape.len() > 4 {
        return Err(OcrError::Inference(format!(
            "unexpected DBNet output rank: {shape:?}"
        )));
    }
    for &lead in &shape[..shape.len() - 2] {
        if lead != 1 {
            return Err(OcrError::Inference(format!(
                "unexpected DBNet leading dimension in shape {shape:?}"
            )));
        }
    }
    let map_h = usize::try_from(shape[shape.len() - 2])
        .map_err(|_| OcrError::Inference(format!("negative DBNet height dim: {shape:?}")))?;
    let map_w = usize::try_from(shape[shape.len() - 1])
        .map_err(|_| OcrError::Inference(format!("negative DBNet width dim: {shape:?}")))?;
    if map_h == 0 || map_w == 0 {
        return Err(OcrError::Inference(format!(
            "invalid empty DBNet output map: {shape:?}"
        )));
    }
    let required = map_h
        .checked_mul(map_w)
        .ok_or_else(|| OcrError::Inference(format!("DBNet output size overflow: {shape:?}")))?;
    if data_len < required {
        return Err(OcrError::Inference(format!(
            "DBNet output buffer truncated: len {data_len} < required {required} ({shape:?})"
        )));
    }
    Ok((map_h, map_w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizer_shape_validation_rejects_malformed_outputs() {
        assert!(validate_recognizer_output_shape(&[1, 10], 10, 1).is_err());
        assert!(validate_recognizer_output_shape(&[1, 10, 0], 0, 1).is_err());
        assert!(validate_recognizer_output_shape(&[2, 10, 5], 100, 1).is_err());
        assert!(validate_recognizer_output_shape(&[1, 10, 5], 49, 1).is_err());
        assert_eq!(
            validate_recognizer_output_shape(&[1, 10, 5], 50, 1).expect("valid"),
            (1, 10, 5)
        );
    }

    #[test]
    fn detector_shape_validation_rejects_malformed_outputs() {
        assert!(validate_detector_output_shape(&[32], 32).is_err());
        assert!(validate_detector_output_shape(&[2, 1, 32, 32], 2048).is_err());
        assert!(validate_detector_output_shape(&[1, 1, 0, 32], 0).is_err());
        assert!(validate_detector_output_shape(&[1, 1, 32, 32], 100).is_err());
        assert_eq!(
            validate_detector_output_shape(&[1, 1, 32, 64], 2048).expect("valid"),
            (32, 64)
        );
    }
}
