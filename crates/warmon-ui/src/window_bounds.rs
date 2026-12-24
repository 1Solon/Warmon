//! Main-window geometry capture, multi-monitor restoration, and off-screen clamping.
//!
//! Persists `[x, y, width, height]`, `WindowPresentation` (`Windowed` / `Maximized` /
//! `Fullscreen`), and the display UUID into `config.toml` so normal restarts and `cargo dev`
//! live-rebuilds reopen WarMon in the exact position and monitor the user left it on.

use std::time::Duration;

use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use warmon_domain::{AppConfig, WindowPresentation};

pub const DEFAULT_MAIN_WINDOW_WIDTH: f32 = 1360.0;
pub const DEFAULT_MAIN_WINDOW_HEIGHT: f32 = 860.0;
pub const MIN_MAIN_WINDOW_WIDTH: i32 = 640;
pub const MIN_MAIN_WINDOW_HEIGHT: i32 = 420;
pub const PERSIST_DEBOUNCE: Duration = Duration::from_millis(250);

const MIN_SAVE_WIDTH: i32 = 200;
const MIN_SAVE_HEIGHT: i32 = 150;
const MIN_VISIBLE_TITLEBAR_PX: i32 = 48;
const MIN_VISIBLE_HORIZONTAL_PX: i32 = 120;

/// Snapshot of the main window's restorable geometry and presentation state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedWindowState {
    pub bounds: [i32; 4],
    pub presentation: WindowPresentation,
    pub display_uuid: Option<String>,
}

/// Platform-independent snapshot of a connected display used for bounds resolution and testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySnapshot {
    pub id: DisplayId,
    pub uuid: Option<String>,
    /// Full display bounds in logical pixels `[x, y, width, height]`.
    pub bounds: [i32; 4],
    /// Usable work-area bounds excluding taskbars/docks `[x, y, width, height]`.
    pub visible_bounds: [i32; 4],
}

/// Reconstruct the last persisted window state from `AppConfig` (for change deduplication).
pub fn persisted_state_from_config(cfg: &AppConfig) -> Option<CapturedWindowState> {
    cfg.main_window_bounds.map(|bounds| CapturedWindowState {
        bounds,
        presentation: cfg.main_window_presentation,
        display_uuid: cfg.main_window_display_uuid.clone(),
    })
}

/// Capture the current main window bounds, presentation state, and display UUID if valid.
pub fn capture_main_window_state(window: &Window, cx: &App) -> Option<CapturedWindowState> {
    let (presentation, raw_bounds) = match window.window_bounds() {
        WindowBounds::Windowed(b) => (WindowPresentation::Windowed, b),
        WindowBounds::Maximized(b) => (WindowPresentation::Maximized, b),
        WindowBounds::Fullscreen(b) => (WindowPresentation::Fullscreen, b),
    };
    let bounds = bounds_to_i32(raw_bounds)?;
    if bounds[2] < MIN_SAVE_WIDTH || bounds[3] < MIN_SAVE_HEIGHT {
        return None;
    }
    let display_uuid = window
        .display(cx)
        .and_then(|d| d.uuid().ok())
        .map(|u| u.to_string());
    Some(CapturedWindowState {
        bounds,
        presentation,
        display_uuid,
    })
}

/// Resolve the initial `WindowBounds` and target `DisplayId` for launching the main window.
///
/// Falls back to centered default dimensions when no saved bounds exist or saved dimensions are
/// invalid. When saved bounds exist, matches the saved display UUID first (handling mixed-DPI
/// multi-monitor setups on Windows) and clamps off-screen or disconnected-monitor rectangles into
/// a connected display.
pub fn resolve_initial_window_options(
    cfg: &AppConfig,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    let displays: Vec<DisplaySnapshot> = cx
        .displays()
        .into_iter()
        .filter_map(|display| {
            let bounds = bounds_to_i32(display.bounds())?;
            let visible_bounds = bounds_to_i32(display.visible_bounds()).unwrap_or(bounds);
            Some(DisplaySnapshot {
                id: display.id(),
                uuid: display.uuid().ok().map(|u| u.to_string()),
                bounds,
                visible_bounds,
            })
        })
        .collect();
    let primary_id = cx.primary_display().map(|d| d.id());

    resolve_window_bounds_for_displays(cfg, &displays, primary_id).unwrap_or_else(|| {
        let centered = Bounds::centered(
            None,
            size(
                px(DEFAULT_MAIN_WINDOW_WIDTH),
                px(DEFAULT_MAIN_WINDOW_HEIGHT),
            ),
            cx,
        );
        (WindowBounds::Windowed(centered), None)
    })
}

/// Pure, testable window-bounds resolution against an explicit display topology.
pub fn resolve_window_bounds_for_displays(
    cfg: &AppConfig,
    displays: &[DisplaySnapshot],
    primary_id: Option<DisplayId>,
) -> Option<(WindowBounds, Option<DisplayId>)> {
    let [saved_x, saved_y, saved_w, saved_h] = cfg.main_window_bounds?;
    if saved_w <= 0 || saved_h <= 0 {
        return None;
    }

    if displays.is_empty() {
        let w = saved_w.max(MIN_MAIN_WINDOW_WIDTH);
        let h = saved_h.max(MIN_MAIN_WINDOW_HEIGHT);
        return Some((
            wrap_presentation([saved_x, saved_y, w, h], cfg.main_window_presentation),
            None,
        ));
    }

    let saved = [saved_x, saved_y, saved_w, saved_h];
    let target = pick_target_display(
        saved,
        cfg.main_window_display_uuid.as_deref(),
        displays,
        primary_id,
    );

    let [_, _, bw, bh] = target.bounds;
    let visible = if target.visible_bounds[2] > 0 && target.visible_bounds[3] > 0 {
        target.visible_bounds
    } else {
        target.bounds
    };

    let min_w = MIN_MAIN_WINDOW_WIDTH.min(bw.max(1));
    let min_h = MIN_MAIN_WINDOW_HEIGHT.min(bh.max(1));
    let w = saved_w.clamp(min_w, bw.max(min_w));
    let h = saved_h.clamp(min_h, bh.max(min_h));

    let (x, y) = if intersection_area(saved, target.bounds) > 0 {
        clamp_within_display(saved_x, saved_y, w, h, target.bounds, visible)
    } else {
        // Saved monitor was unplugged or relocated in OS display settings: keep the user's
        // window size and re-center it cleanly inside the target display's usable work area.
        let cx_x = visible[0].saturating_add((visible[2] - w) / 2);
        let cx_y = visible[1].saturating_add((visible[3] - h) / 2);
        clamp_within_display(cx_x, cx_y, w, h, target.bounds, visible)
    };

    Some((
        wrap_presentation([x, y, w, h], cfg.main_window_presentation),
        Some(target.id),
    ))
}

fn pick_target_display<'a>(
    saved: [i32; 4],
    saved_uuid: Option<&str>,
    displays: &'a [DisplaySnapshot],
    primary_id: Option<DisplayId>,
) -> &'a DisplaySnapshot {
    // 1. Exact display UUID match (handles mixed-DPI monitors whose logical rects overlap).
    if let Some(uuid) = saved_uuid
        && let Some(found) = displays.iter().find(|d| d.uuid.as_deref() == Some(uuid))
    {
        return found;
    }

    // 2. Display containing the center point of the saved window.
    if let Some(found) = displays.iter().find(|d| center_in_rect(saved, d.bounds)) {
        return found;
    }

    // 3. Display with the largest non-zero overlap area.
    if let Some(found) = displays
        .iter()
        .filter_map(|d| {
            let area = intersection_area(saved, d.bounds);
            (area > 0).then_some((area, d))
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, d)| d)
    {
        return found;
    }

    // 4. Primary display fallback (or first connected display).
    primary_id
        .and_then(|pid| displays.iter().find(|d| d.id == pid))
        .unwrap_or(&displays[0])
}

fn clamp_within_display(
    saved_x: i32,
    saved_y: i32,
    w: i32,
    h: i32,
    bounds: [i32; 4],
    visible: [i32; 4],
) -> (i32, i32) {
    let [bx, by, bw, bh] = bounds;
    let b_right = bx.saturating_add(bw);
    let b_bottom = by.saturating_add(bh);
    let v_left = visible[0];
    let v_right = visible[0].saturating_add(visible[2]);
    let v_bottom = visible[1].saturating_add(visible[3]);

    // Vertical: keep top at or below `by` (avoiding top-taskbar workspace-coord drift on Windows)
    // while ensuring the titlebar stays reachable above a bottom taskbar and the window center
    // stays inside `bounds` (required by GPUI Windows `check_given_bounds`).
    let titlebar_guard = MIN_VISIBLE_TITLEBAR_PX.min(h);
    let max_y = (v_bottom - titlebar_guard)
        .min(b_bottom - 1 - h / 2)
        .max(by);
    let y = saved_y.clamp(by, max_y);

    // Horizontal: keep at least `MIN_VISIBLE_HORIZONTAL_PX` inside the usable area and keep the
    // window center inside `bounds`.
    let edge_guard = MIN_VISIBLE_HORIZONTAL_PX.min(w);
    let min_x = (bx - w / 2).max(v_left + edge_guard - w);
    let max_x = (v_right - edge_guard).min(b_right - 1 - w / 2).max(min_x);
    let x = saved_x.clamp(min_x, max_x);

    (x, y)
}

fn wrap_presentation(rect: [i32; 4], presentation: WindowPresentation) -> WindowBounds {
    let bounds = Bounds::new(
        point(px(rect[0] as f32), px(rect[1] as f32)),
        size(px(rect[2] as f32), px(rect[3] as f32)),
    );
    match presentation {
        WindowPresentation::Windowed => WindowBounds::Windowed(bounds),
        WindowPresentation::Maximized => WindowBounds::Maximized(bounds),
        WindowPresentation::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}

fn bounds_to_i32(bounds: Bounds<Pixels>) -> Option<[i32; 4]> {
    let x = bounds.origin.x.as_f32();
    let y = bounds.origin.y.as_f32();
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
        return None;
    }
    Some([
        x.round() as i32,
        y.round() as i32,
        w.round() as i32,
        h.round() as i32,
    ])
}

fn center_in_rect(window: [i32; 4], display: [i32; 4]) -> bool {
    let cx = i64::from(window[0]) + i64::from(window[2]) / 2;
    let cy = i64::from(window[1]) + i64::from(window[3]) / 2;
    let left = i64::from(display[0]);
    let top = i64::from(display[1]);
    let right = left + i64::from(display[2]);
    let bottom = top + i64::from(display[3]);
    cx >= left && cx < right && cy >= top && cy < bottom
}

fn intersection_area(a: [i32; 4], b: [i32; 4]) -> i64 {
    let x0 = i64::from(a[0]).max(i64::from(b[0]));
    let y0 = i64::from(a[1]).max(i64::from(b[1]));
    let x1 = (i64::from(a[0]) + i64::from(a[2])).min(i64::from(b[0]) + i64::from(b[2]));
    let y1 = (i64::from(a[1]) + i64::from(a[3])).min(i64::from(b[1]) + i64::from(b[3]));
    let w = (x1 - x0).max(0);
    let h = (y1 - y0).max(0);
    w * h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u64, uuid: &str, bounds: [i32; 4], visible_bounds: [i32; 4]) -> DisplaySnapshot {
        DisplaySnapshot {
            id: DisplayId::new(id),
            uuid: Some(uuid.to_owned()),
            bounds,
            visible_bounds,
        }
    }

    fn rect_of(wb: WindowBounds) -> [i32; 4] {
        bounds_to_i32(wb.get_bounds()).expect("finite bounds")
    }

    #[test]
    fn returns_none_when_no_bounds_saved_or_dimensions_invalid() {
        let displays = [display(1, "mon-1", [0, 0, 1920, 1080], [0, 0, 1920, 1040])];
        let cfg = AppConfig::default();
        assert_eq!(
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1))),
            None
        );

        let bad_cfg = AppConfig {
            main_window_bounds: Some([100, 100, 0, 800]),
            ..Default::default()
        };
        assert_eq!(
            resolve_window_bounds_for_displays(&bad_cfg, &displays, Some(DisplayId::new(1))),
            None
        );
    }

    #[test]
    fn preserves_exact_in_bounds_position_and_size_without_drift() {
        let displays = [display(1, "mon-1", [0, 0, 1920, 1080], [0, 0, 1920, 1040])];
        let cfg = AppConfig {
            main_window_bounds: Some([42, 18, 1280, 780]),
            main_window_presentation: WindowPresentation::Windowed,
            main_window_display_uuid: Some("mon-1".to_owned()),
            ..Default::default()
        };
        let (wb, did) =
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
                .expect("restored bounds");
        assert!(matches!(wb, WindowBounds::Windowed(_)));
        assert_eq!(rect_of(wb), [42, 18, 1280, 780]);
        assert_eq!(did, Some(DisplayId::new(1)));
    }

    #[test]
    fn restores_window_on_left_monitor_with_negative_coordinates() {
        let displays = [
            display(1, "primary", [0, 0, 1920, 1080], [0, 0, 1920, 1040]),
            display(
                2,
                "left-mon",
                [-1920, 0, 1920, 1080],
                [-1920, 0, 1920, 1040],
            ),
        ];
        let cfg = AppConfig {
            main_window_bounds: Some([-1600, 90, 1360, 860]),
            main_window_presentation: WindowPresentation::Windowed,
            main_window_display_uuid: Some("left-mon".to_owned()),
            ..Default::default()
        };
        let (wb, did) =
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
                .expect("restored bounds");
        assert_eq!(rect_of(wb), [-1600, 90, 1360, 860]);
        assert_eq!(did, Some(DisplayId::new(2)));
    }

    #[test]
    fn uses_display_uuid_to_disambiguate_mixed_dpi_overlapping_logical_bounds() {
        // Primary 1920x1080 @ 100% -> logical [0..1920, 0..1080].
        // Secondary 3840x2160 @ 200% to the right -> GPUI Windows logical [960..2880, 0..1080].
        let displays = [
            display(1, "primary-100", [0, 0, 1920, 1080], [0, 0, 1920, 1040]),
            display(2, "uhd-200", [960, 0, 1920, 1080], [960, 0, 1920, 1040]),
        ];
        let cfg = AppConfig {
            main_window_bounds: Some([1000, 80, 1360, 860]),
            main_window_presentation: WindowPresentation::Maximized,
            main_window_display_uuid: Some("uhd-200".to_owned()),
            ..Default::default()
        };
        let (wb, did) =
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
                .expect("restored bounds");
        assert!(matches!(wb, WindowBounds::Maximized(_)));
        assert_eq!(rect_of(wb), [1000, 80, 1360, 860]);
        assert_eq!(did, Some(DisplayId::new(2)));
    }

    #[test]
    fn recenters_preserving_size_when_saved_monitor_is_unplugged() {
        let displays = [display(
            1,
            "primary",
            [0, 0, 1920, 1080],
            [0, 0, 1920, 1040],
        )];
        let cfg = AppConfig {
            main_window_bounds: Some([2200, 120, 1200, 760]),
            main_window_presentation: WindowPresentation::Windowed,
            main_window_display_uuid: Some("unplugged-mon".to_owned()),
            ..Default::default()
        };
        let (wb, did) =
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
                .expect("clamped onto primary");
        assert_eq!(did, Some(DisplayId::new(1)));
        assert_eq!(rect_of(wb), [360, 140, 1200, 760]);
    }

    #[test]
    fn does_not_drift_downward_with_top_taskbar() {
        let displays = [display(
            1,
            "primary",
            [0, 0, 1920, 1080],
            [0, 40, 1920, 1040],
        )];
        let cfg = AppConfig {
            main_window_bounds: Some([100, 0, 1360, 860]),
            main_window_presentation: WindowPresentation::Windowed,
            main_window_display_uuid: Some("primary".to_owned()),
            ..Default::default()
        };
        let (wb, _) = resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
            .expect("restored");
        assert_eq!(rect_of(wb), [100, 0, 1360, 860]);
    }

    #[test]
    fn clamps_offscreen_titlebar_and_oversized_dimensions() {
        let displays = [display(1, "laptop", [0, 0, 1280, 720], [0, 0, 1280, 680])];
        let cfg = AppConfig {
            main_window_bounds: Some([100, -250, 2000, 1200]),
            main_window_presentation: WindowPresentation::Fullscreen,
            main_window_display_uuid: Some("laptop".to_owned()),
            ..Default::default()
        };
        let (wb, did) =
            resolve_window_bounds_for_displays(&cfg, &displays, Some(DisplayId::new(1)))
                .expect("clamped");
        assert!(matches!(wb, WindowBounds::Fullscreen(_)));
        assert_eq!(did, Some(DisplayId::new(1)));
        let r = rect_of(wb);
        assert_eq!(r[2], 1280);
        assert_eq!(r[3], 720);
        assert!(r[1] >= 0);
        assert!(center_in_rect(r, [0, 0, 1280, 720]));
    }
}
