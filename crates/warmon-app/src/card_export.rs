//! Offscreen headless `tiny-skia` PNG summary card exporter (`M5.1`, `11-views-runs-dashboard-and-settings.md`).
//! Uses deterministic vector geometry + a built-in 5×7 bitmap glyph rasterizer so rendered cards
//! have ZERO OS/GPU/font-hinting drift across Linux and Windows CI!

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use warmon_domain::{ArbiRun, ProfitTakerPhaseSplit, ProfitTakerRun};

use crate::AppError;

pub const CARD_WIDTH: u32 = 800;
pub const CARD_HEIGHT: u32 = 420;

/// Render a deterministic Arbitration run summary card to PNG bytes via `tiny-skia`.
pub fn render_arbi_summary_card_png(run: &ArbiRun) -> Result<Vec<u8>, AppError> {
    let mut pixmap = Pixmap::new(CARD_WIDTH, CARD_HEIGHT)
        .ok_or_else(|| AppError::Runtime("pixmap alloc failed".into()))?;
    draw_card_backdrop(
        &mut pixmap,
        Color::from_rgba8(14, 18, 28, 255),
        Color::from_rgba8(214, 174, 92, 255),
    );

    draw_text(
        &mut pixmap,
        32,
        28,
        3,
        "WARMON ARBITRATION SUMMARY",
        Color::from_rgba8(214, 174, 92, 255),
    );
    draw_text(
        &mut pixmap,
        32,
        74,
        2,
        &format!(
            "NODE: {}   TYPE: {}",
            run.node_id.to_ascii_uppercase(),
            run.mission_type.to_ascii_uppercase()
        ),
        Color::from_rgba8(226, 232, 240, 255),
    );
    draw_text(
        &mut pixmap,
        32,
        108,
        2,
        &format!(
            "ROTATIONS: {}   DRONES: {}   ACTUAL VITUS: {}",
            run.rotations,
            run.drones_killed,
            run.actual_vitus
                .map_or_else(|| "--".to_owned(), |v| v.to_string())
        ),
        Color::from_rgba8(148, 163, 184, 255),
    );

    // Draw Vitus Luck bar gauge (0..100%).
    let luck_pct = run.luck_percentile.unwrap_or(50.0).clamp(0.0, 100.0) as f32;
    draw_text(
        &mut pixmap,
        32,
        162,
        2,
        &format!("VITUS LUCK PERCENTILE: {luck_pct:.1}%"),
        Color::from_rgba8(56, 189, 248, 255),
    );
    fill_rect(
        &mut pixmap,
        32.0,
        194.0,
        736.0,
        26.0,
        Color::from_rgba8(30, 41, 59, 255),
    );
    fill_rect(
        &mut pixmap,
        32.0,
        194.0,
        (736.0 * (luck_pct / 100.0)).max(6.0),
        26.0,
        Color::from_rgba8(56, 189, 248, 255),
    );

    // Draw drone kill / expected Vitus KPI tiles.
    let dur_min = (run.active_duration_ms as f64) / 60_000.0;
    let dpm = f64::from(run.drones_killed) / dur_min.max(0.1);
    draw_kpi_box(
        &mut pixmap,
        32.0,
        250.0,
        228.0,
        120.0,
        "DURATION",
        &format!("{dur_min:.1} MIN"),
    );
    draw_kpi_box(
        &mut pixmap,
        286.0,
        250.0,
        228.0,
        120.0,
        "DRONES / MIN",
        &format!("{dpm:.1}"),
    );
    draw_kpi_box(
        &mut pixmap,
        540.0,
        250.0,
        228.0,
        120.0,
        "EXP VITUS",
        &format!("{:.1}", run.expected_vitus_mean.unwrap_or(0.0)),
    );

    pixmap
        .encode_png()
        .map_err(|e| AppError::Runtime(format!("encode_png failed: {e}")))
}

/// Render a deterministic Profit-Taker 4-phase summary card to PNG bytes via `tiny-skia`.
pub fn render_pt_summary_card_png(run: &ProfitTakerRun) -> Result<Vec<u8>, AppError> {
    let mut pixmap = Pixmap::new(CARD_WIDTH, CARD_HEIGHT)
        .ok_or_else(|| AppError::Runtime("pixmap alloc failed".into()))?;
    draw_card_backdrop(
        &mut pixmap,
        Color::from_rgba8(18, 14, 26, 255),
        Color::from_rgba8(244, 114, 182, 255),
    );

    draw_text(
        &mut pixmap,
        32,
        28,
        3,
        "WARMON PROFIT-TAKER SUMMARY",
        Color::from_rgba8(244, 114, 182, 255),
    );
    let total_s = (run.total_ms as f64) / 1_000.0;
    let flight_s = run.flight_ms.map_or_else(
        || "--".to_owned(),
        |f| format!("{:.2}S", (f as f64) / 1_000.0),
    );
    draw_text(
        &mut pixmap,
        32,
        76,
        2,
        &format!(
            "TOTAL: {total_s:.2}S   FLIGHT: {flight_s}   COMPLETE: {}",
            if run.complete { "YES" } else { "NO" }
        ),
        Color::from_rgba8(226, 232, 240, 255),
    );

    let splits: Vec<ProfitTakerPhaseSplit> =
        serde_json::from_str(&run.phases_json).unwrap_or_default();
    let max_phase_ms = splits.iter().map(|s| s.total_ms).max().unwrap_or(1).max(1) as f32;
    for (idx, split) in splits.iter().take(4).enumerate() {
        let y = 136.0 + (idx as f32) * 58.0;
        let sec = (split.total_ms as f64) / 1_000.0;
        draw_text(
            &mut pixmap,
            32,
            y as i32,
            2,
            &format!("P{} {:5.2}S", split.phase, sec),
            Color::from_rgba8(203, 213, 225, 255),
        );
        fill_rect(
            &mut pixmap,
            180.0,
            y,
            588.0,
            24.0,
            Color::from_rgba8(39, 32, 56, 255),
        );
        let w = (588.0 * (split.total_ms as f32 / max_phase_ms)).max(8.0);
        fill_rect(
            &mut pixmap,
            180.0,
            y,
            w,
            24.0,
            Color::from_rgba8(244, 114, 182, 255),
        );
    }

    pixmap
        .encode_png()
        .map_err(|e| AppError::Runtime(format!("encode_png failed: {e}")))
}

fn draw_card_backdrop(pixmap: &mut Pixmap, bg: Color, accent: Color) {
    pixmap.fill(bg);
    fill_rect(pixmap, 0.0, 0.0, CARD_WIDTH as f32, 8.0, accent);
    let mut pb = PathBuilder::new();
    if let Some(r) = Rect::from_xywh(
        12.0,
        16.0,
        (CARD_WIDTH - 24) as f32,
        (CARD_HEIGHT - 28) as f32,
    ) {
        pb.push_rect(r);
    }
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(51, 65, 85, 255));
        let stroke = Stroke {
            width: 2.0,
            ..Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_kpi_box(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, label: &str, value: &str) {
    fill_rect(pixmap, x, y, w, h, Color::from_rgba8(23, 30, 46, 255));
    draw_text(
        pixmap,
        (x + 14.0) as i32,
        (y + 18.0) as i32,
        2,
        label,
        Color::from_rgba8(148, 163, 184, 255),
    );
    draw_text(
        pixmap,
        (x + 14.0) as i32,
        (y + 56.0) as i32,
        3,
        value,
        Color::from_rgba8(248, 250, 252, 255),
    );
}

fn fill_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut paint = Paint::default();
        paint.set_color(color);
        pixmap.fill_rect(r, &paint, Transform::identity(), None);
    }
}

/// Deterministic 5×7 ASCII bitmap glyph renderer (guaranteed pixel-identical across OSes).
fn draw_text(pixmap: &mut Pixmap, x: i32, y: i32, scale: i32, text: &str, color: Color) {
    let mut cx = x;
    let mut paint = Paint::default();
    paint.set_color(color);
    let mut pb = PathBuilder::new();
    for ch in text.chars() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5 {
                if (bits >> (4 - col)) & 1 != 0 {
                    let px = (cx + col * scale) as f32;
                    let py = (y + (row as i32) * scale) as f32;
                    if let Some(r) = Rect::from_xywh(px, py, scale as f32, scale as f32) {
                        pb.push_rect(r);
                    }
                }
            }
        }
        cx += 6 * scale;
    }
    if let Some(path) = pb.finish() {
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn goldens_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(std::path::Path::parent)
            .expect("workspace root")
            .join("tests/fixtures/goldens/cards")
    }

    fn verify_or_update_golden(filename: &str, actual_png: &[u8]) {
        let dir = goldens_dir();
        let path = dir.join(filename);
        if std::env::var_os("UPDATE_GOLDENS").is_some() || !path.exists() {
            std::fs::create_dir_all(&dir).expect("mkdir goldens");
            std::fs::write(&path, actual_png).expect("write golden");
        }
        let expected_png = std::fs::read(&path).expect("read golden");
        let exp = image::load_from_memory(&expected_png)
            .expect("decode expected")
            .to_rgba8();
        let act = image::load_from_memory(actual_png)
            .expect("decode actual")
            .to_rgba8();
        assert_eq!(
            exp.dimensions(),
            act.dimensions(),
            "golden dimensions mismatch"
        );

        let total_px = (exp.width() * exp.height()) as usize;
        let mut differing_px = 0usize;
        for (ep, ap) in exp.pixels().zip(act.pixels()) {
            let max_diff =
                ep.0.iter()
                    .zip(ap.0.iter())
                    .map(|(&a, &b)| a.abs_diff(b))
                    .max()
                    .unwrap_or(0);
            if max_diff > 2 {
                differing_px += 1;
            }
        }
        let diff_pct = (differing_px as f64 / total_px.max(1) as f64) * 100.0;
        assert!(
            diff_pct <= 0.5,
            "golden PNG {filename} differed on {diff_pct:.3}% pixels (limit <= 0.5%)"
        );
    }

    #[test]
    fn offscreen_tiny_skia_summary_cards_match_committed_goldens() {
        let arbi = ArbiRun {
            id: "arbi-golden-1".into(),
            started_at_ms: 1_000,
            ended_at_ms: Some(1_801_000),
            node_id: "SOLNODE100".into(),
            mission_type: "DEFENSE".into(),
            waves_per_rotation: 5,
            active_duration_ms: 1_800_000,
            rotations: 6,
            drones_killed: 240,
            valid_enemies_killed: 3_200,
            avg_drone_interval_ms: Some(7_500.0),
            expected_vitus_mean: Some(28.8),
            expected_vitus_std: Some(5.2),
            luck_percentile: Some(82.5),
            actual_vitus: Some(34),
            quantiles_json: None,
            squad_json: None,
            saturation_bins_json: None,
            spawn_coords_json: None,
            end_reason: "completed".into(),
            source: "ee_log".into(),
            raw_log_relpath: None,
            tags_json: None,
            notes: None,
        };
        let arbi_png = render_arbi_summary_card_png(&arbi).expect("render arbi");
        verify_or_update_golden("arbi_summary_golden.png", &arbi_png);

        let pt = ProfitTakerRun {
            id: "pt-golden-1".into(),
            started_at_ms: 1_000,
            ended_at_ms: Some(95_000),
            flight_ms: Some(8_200),
            flight_unreliable: false,
            total_ms: 94_000,
            complete: true,
            bugged: false,
            host_migration: false,
            end_reason: "completed".into(),
            source: "ee_log".into(),
            squad_json: None,
            phases_json: serde_json::to_string(&vec![
                ProfitTakerPhaseSplit {
                    phase: 1,
                    shield_ms: 6_000,
                    armor_ms: 7_000,
                    pylon_ms: 7_000,
                    total_ms: 20_000,
                },
                ProfitTakerPhaseSplit {
                    phase: 2,
                    shield_ms: 7_000,
                    armor_ms: 7_000,
                    pylon_ms: 8_000,
                    total_ms: 22_000,
                },
                ProfitTakerPhaseSplit {
                    phase: 3,
                    shield_ms: 8_000,
                    armor_ms: 7_000,
                    pylon_ms: 8_000,
                    total_ms: 23_000,
                },
                ProfitTakerPhaseSplit {
                    phase: 4,
                    shield_ms: 6_000,
                    armor_ms: 7_000,
                    pylon_ms: 7_000,
                    total_ms: 20_000,
                },
            ])
            .expect("json"),
            raw_log_relpath: None,
            tags_json: None,
            notes: None,
        };
        let pt_png = render_pt_summary_card_png(&pt).expect("render pt");
        verify_or_update_golden("pt_summary_golden.png", &pt_png);
    }
}
