//! Live floating KIM Dialogue Guide overlay window (`WaylandLayerShell` / `Win32Topmost` / X11).
//!
//! Automatically opens when Warframe logs `Starting dialogue <ConvoId>` in `EE.log` (or when
//! previewed from Settings → Overlay), stays non-focus-stealing above the game, tracks visited
//! nodes in real time, and lets the user toggle `Max Chem` / `Romance` mode or flip assumed
//! script flags with one click.

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(target_os = "linux")]
use std::sync::OnceLock;

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, DisplayId, FontWeight,
    InteractiveElement, IntoElement, ParentElement, PlatformDisplay, Render, ScrollHandle, Size,
    StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, div, point, px,
};
use gpui_kit::assets::IconName;
use warmon_app::AppCommand;
use warmon_domain::{AnchorCorner, KimChoiceStep, KimGuideSolution, KimOptimizeMode, OverlayRole};

use crate::components::{
    ButtonVariant, compact_action_button, icon_button, ui_icon, vertical_scrollbar,
};
use crate::i18n::{I18n, MsgKey};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::platform_window::{PresentationTier, detect_presentation_tier};
use crate::store::UiStore;
use crate::theme::WarMonTheme;

const OVERLAY_WIDTH_PX: f32 = 348.0;
const OVERLAY_HEIGHT_PX: f32 = 420.0;
const OVERLAY_MARGIN_PX: f32 = 20.0;

#[derive(Default)]
struct OpenOverlaySlot {
    handle: Option<AnyWindowHandle>,
    anchor: Option<AnchorCorner>,
    display_id: Option<DisplayId>,
    opening_target: Option<(AnchorCorner, Option<DisplayId>)>,
    open_gen: u64,
}

/// Shared handle allowing `lib.rs` to close any active KIM overlay window on main-window exit.
#[derive(Clone, Default)]
pub struct KimOverlayController {
    slot: Rc<RefCell<OpenOverlaySlot>>,
}

impl KimOverlayController {
    /// Clear our cached handle if the overlay window was closed directly or by the compositor.
    pub fn on_window_closed(&self, closed_id: gpui::WindowId) {
        let mut slot = self.slot.borrow_mut();
        if slot
            .handle
            .is_some_and(|handle| handle.window_id() == closed_id)
        {
            slot.handle = None;
            slot.anchor = None;
            slot.display_id = None;
        }
    }

    /// Close the floating KIM overlay window if currently open.
    pub fn close_if_open(&self, cx: &mut App) {
        let handle = {
            let mut slot = self.slot.borrow_mut();
            slot.open_gen = slot.open_gen.saturating_add(1);
            slot.anchor = None;
            slot.display_id = None;
            slot.opening_target = None;
            slot.handle.take()
        };
        if let Some(h) = handle {
            tracing::info!("closing floating KIM overlay window");
            let _ = h.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
    }

    fn sync(&self, cx: &mut App) {
        let Some(store) = cx.try_global::<UiStore>().cloned() else {
            return;
        };
        let tel = store.telemetry.read(cx).snapshot().clone();
        let cfg = store.config.read(cx).snapshot().clone();
        let role_cfg = cfg.overlay.roles.get(&OverlayRole::KimGuide);
        let enabled = role_cfg.is_none_or(|r| r.enabled);
        let anchor = role_cfg.map_or(AnchorCorner::TopRight, |r| r.anchor.corner);
        let configured_uuid = role_cfg.and_then(|r| r.display_uuid.as_deref());
        let should_show = enabled && tel.kim_overlay.visible && tel.kim_overlay.solution.is_some();

        let (currently_open, current_anchor, current_display, opening_target) = {
            let slot = self.slot.borrow();
            (
                slot.handle.is_some(),
                slot.anchor,
                slot.display_id,
                slot.opening_target,
            )
        };

        if !should_show {
            if currently_open || opening_target.is_some() {
                self.close_if_open(cx);
            }
            return;
        }

        let target_display = resolve_target_display(configured_uuid, cx);
        let target_display_id = target_display.as_ref().map(|d| d.id());
        let target_key = (anchor, target_display_id);

        if (currently_open
            && current_anchor == Some(anchor)
            && current_display == target_display_id)
            || opening_target == Some(target_key)
        {
            return;
        }

        if currently_open {
            self.close_if_open(cx);
        }

        let open_gen = {
            let mut slot = self.slot.borrow_mut();
            slot.open_gen = slot.open_gen.saturating_add(1);
            slot.opening_target = Some(target_key);
            slot.open_gen
        };

        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let tier = detect_presentation_tier();
        let convo_id = tel
            .kim_overlay
            .solution
            .as_ref()
            .map_or("", |s| s.convo_id.as_str());
        tracing::info!(
            convo_id,
            ?anchor,
            display_id = ?target_display_id,
            "opening floating KIM overlay window"
        );
        let bounds = popup_bounds_for(anchor, target_display.as_deref());
        let slot_ref = Rc::clone(&self.slot);

        cx.spawn(async move |cx| {
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            let opened: anyhow::Result<AnyWindowHandle> =
                if tier == PresentationTier::WaylandLayerShell {
                    let layer_task = cx.update(|cx| {
                        cx.open_window(
                            layer_shell_window_options(anchor, target_display_id),
                            |_window, cx| cx.new(KimOverlayView::new),
                        )
                    });
                    match layer_task.await {
                        Ok(h) => Ok(h.into()),
                        Err(err) => {
                            tracing::warn!(
                                %err,
                                "Wayland LayerShell rejected by compositor; falling back to PopUp overlay"
                            );
                            let popup_task = cx.update(|cx| {
                                cx.open_window(
                                    popup_window_options(bounds, target_display_id),
                                    |_window, cx| cx.new(KimOverlayView::new),
                                )
                            });
                            popup_task.await.map(Into::into)
                        }
                    }
                } else {
                    let popup_task = cx.update(|cx| {
                        cx.open_window(
                            popup_window_options(bounds, target_display_id),
                            |_window, cx| cx.new(KimOverlayView::new),
                        )
                    });
                    popup_task.await.map(Into::into)
                };

            #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
            let opened: anyhow::Result<AnyWindowHandle> = {
                let popup_task = cx.update(|cx| {
                    cx.open_window(
                        popup_window_options(bounds, target_display_id),
                        |_window, cx| cx.new(KimOverlayView::new),
                    )
                });
                popup_task.await.map(Into::into)
            };

            cx.update(|cx| match opened {
                Ok(handle) => {
                    let stale = {
                        let mut slot = slot_ref.borrow_mut();
                        if slot.open_gen == open_gen {
                            slot.opening_target = None;
                            slot.anchor = Some(anchor);
                            slot.display_id = target_display_id;
                            slot.handle = Some(handle);
                            false
                        } else {
                            true
                        }
                    };
                    if stale {
                        let _ = handle.update(cx, |_, window, _| {
                            window.remove_window();
                        });
                    }
                }
                Err(err) => {
                    let mut slot = slot_ref.borrow_mut();
                    if slot.open_gen == open_gen {
                        slot.opening_target = None;
                    }
                    tracing::warn!(%err, "failed to open floating KIM overlay window");
                }
            });
        })
        .detach();
    }
}

/// Subscribe to `UiStore.telemetry` and `UiStore.config` to open/close the live KIM overlay window.
pub fn install_kim_overlay_controller(store: &UiStore, cx: &mut App) -> KimOverlayController {
    let controller = KimOverlayController::default();

    let ctrl_tel = controller.clone();
    cx.observe(&store.telemetry, move |_, cx| {
        ctrl_tel.sync(cx);
    })
    .detach();

    let ctrl_cfg = controller.clone();
    cx.observe(&store.config, move |_, cx| {
        ctrl_cfg.sync(cx);
    })
    .detach();

    let ctrl_closed = controller.clone();
    cx.on_window_closed(move |_, closed_id| {
        ctrl_closed.on_window_closed(closed_id);
    })
    .detach();

    controller.sync(cx);
    controller
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn layer_anchor_for(corner: AnchorCorner) -> Anchor {
    match corner {
        AnchorCorner::TopLeft | AnchorCorner::CenterLeft => Anchor::TOP | Anchor::LEFT,
        AnchorCorner::TopCenter => Anchor::TOP,
        AnchorCorner::TopRight | AnchorCorner::CenterRight | AnchorCorner::Center => {
            Anchor::TOP | Anchor::RIGHT
        }
        AnchorCorner::BottomLeft => Anchor::BOTTOM | Anchor::LEFT,
        AnchorCorner::BottomCenter => Anchor::BOTTOM,
        AnchorCorner::BottomRight => Anchor::BOTTOM | Anchor::RIGHT,
    }
}

/// Describe connected displays in deterministic visual order (primary first, then left-to-right)
/// for Settings → Overlay monitor selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDisplayOption {
    pub uuid: String,
    pub label: String,
    pub is_primary: bool,
}

pub fn list_connected_displays(cx: &App) -> Vec<ConnectedDisplayOption> {
    let displays = cx.displays();
    let primary_id = resolve_primary_display_id(&displays, cx);
    let mut rows: Vec<(i32, i32, i32, i32, String, bool)> = displays
        .into_iter()
        .filter_map(|d| {
            let uuid = d.uuid().ok()?.to_string();
            let bounds = d.bounds();
            let pos_x = f32::from(bounds.origin.x).round() as i32;
            let pos_y = f32::from(bounds.origin.y).round() as i32;
            let width = f32::from(bounds.size.width).round() as i32;
            let height = f32::from(bounds.size.height).round() as i32;
            let is_primary = primary_id == Some(d.id());
            Some((pos_x, pos_y, width, height, uuid, is_primary))
        })
        .collect();
    rows.sort_by_key(|r| (!r.5, r.0, r.1));
    rows.into_iter()
        .enumerate()
        .map(|(idx, (_, _, w, h, uuid, is_primary))| {
            let orient = if w >= h { "Landscape" } else { "Portrait" };
            let tag = if is_primary { " · Primary" } else { "" };
            ConnectedDisplayOption {
                uuid,
                label: format!("Display {} ({w}×{h} {orient}{tag})", idx + 1),
                is_primary,
            }
        })
        .collect()
}

fn resolve_primary_display_id(displays: &[Rc<dyn PlatformDisplay>], cx: &App) -> Option<DisplayId> {
    if let Some(primary) = cx.primary_display() {
        return Some(primary.id());
    }
    #[cfg(target_os = "linux")]
    if let Some((px, py, pw, ph)) = detect_linux_primary_geometry() {
        // Match exact origin+size first, then size-only (handles fractional scale offsets).
        if let Some(d) = displays.iter().find(|d| {
            let b = d.bounds();
            let dx = (f32::from(b.origin.x).round() as i32 - px).abs();
            let dy = (f32::from(b.origin.y).round() as i32 - py).abs();
            let dw = (f32::from(b.size.width).round() as i32 - pw).abs();
            let dh = (f32::from(b.size.height).round() as i32 - ph).abs();
            dx <= 4 && dy <= 4 && dw <= 4 && dh <= 4
        }) {
            return Some(d.id());
        }
        if let Some(d) = displays.iter().find(|d| {
            let b = d.bounds();
            let dw = (f32::from(b.size.width).round() as i32 - pw).abs();
            let dh = (f32::from(b.size.height).round() as i32 - ph).abs();
            dw <= 4 && dh <= 4
        }) {
            return Some(d.id());
        }
    }
    // Fallback heuristic: prefer the largest landscape monitor (gaming display over portrait side monitor).
    displays
        .iter()
        .max_by_key(|d| {
            let b = d.bounds();
            let w = f32::from(b.size.width).round() as i64;
            let h = f32::from(b.size.height).round() as i64;
            let landscape = i64::from(w >= h);
            (landscape, w.saturating_mul(h))
        })
        .map(|d| d.id())
}

fn resolve_target_display(
    configured_uuid: Option<&str>,
    cx: &App,
) -> Option<Rc<dyn PlatformDisplay>> {
    let displays = cx.displays();
    if let Some(wanted) = configured_uuid
        && let Some(found) = displays
            .iter()
            .find(|d| d.uuid().is_ok_and(|u| u.to_string() == wanted))
    {
        return Some(Rc::clone(found));
    }
    let primary_id = resolve_primary_display_id(&displays, cx)?;
    displays.into_iter().find(|d| d.id() == primary_id)
}

#[cfg(target_os = "linux")]
fn probe_linux_primary_geometry_blocking() -> Option<(i32, i32, i32, i32)> {
    if let Ok(out) = std::process::Command::new("xrandr")
        .arg("--listmonitors")
        .output()
        && out.status.success()
        && let Some(geom) = parse_xrandr_primary_geometry(&String::from_utf8_lossy(&out.stdout))
    {
        return Some(geom);
    }
    if let Ok(out) = std::process::Command::new("kscreen-doctor")
        .arg("-o")
        .output()
        && out.status.success()
        && let Some(geom) = parse_kscreen_primary_geometry(&String::from_utf8_lossy(&out.stdout))
    {
        return Some(geom);
    }
    None
}

/// Non-blocking Linux primary monitor geometry lookup. Spawns a single background probe thread on
/// first call so GPUI foreground rendering is never blocked by external display CLI utilities.
#[cfg(target_os = "linux")]
fn detect_linux_primary_geometry() -> Option<(i32, i32, i32, i32)> {
    static CACHED: OnceLock<Option<(i32, i32, i32, i32)>> = OnceLock::new();
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = std::thread::Builder::new()
            .name("warmon-linux-display-probe".to_owned())
            .spawn(|| {
                let _ = CACHED.set(probe_linux_primary_geometry_blocking());
            });
    }
    CACHED.get().copied().flatten()
}

#[cfg(any(target_os = "linux", test))]
fn parse_xrandr_primary_geometry(stdout: &str) -> Option<(i32, i32, i32, i32)> {
    // Example line: " 0: +*DP-2 2560/597x1440/336+1440+496  DP-2"
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let _idx = parts.next()?;
        let Some(name_tok) = parts.next() else {
            continue;
        };
        if !name_tok.contains('*') {
            continue;
        }
        let geom = parts.next()?;
        let (size_part, rest) = geom.split_once('+')?;
        let (x_str, y_str) = rest.split_once('+')?;
        let (w_part, h_part) = size_part.split_once('x')?;
        let w = w_part.split('/').next()?.parse::<i32>().ok()?;
        let h = h_part.split('/').next()?.parse::<i32>().ok()?;
        let x = x_str.parse::<i32>().ok()?;
        let y = y_str.parse::<i32>().ok()?;
        return Some((x, y, w, h));
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_kscreen_primary_geometry(stdout: &str) -> Option<(i32, i32, i32, i32)> {
    let mut in_primary = false;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.starts_with("Output:") {
            in_primary = false;
        } else if line == "priority 1" {
            in_primary = true;
        } else if in_primary && let Some(rest) = line.strip_prefix("Geometry:") {
            let mut parts = rest.split_whitespace();
            let (x_str, y_str) = parts.next()?.split_once(',')?;
            let (w_str, h_str) = parts.next()?.split_once('x')?;
            return Some((
                x_str.parse().ok()?,
                y_str.parse().ok()?,
                w_str.parse().ok()?,
                h_str.parse().ok()?,
            ));
        }
    }
    None
}

fn popup_bounds_for(
    corner: AnchorCorner,
    display: Option<&dyn PlatformDisplay>,
) -> Bounds<gpui::Pixels> {
    let size = Size::new(px(OVERLAY_WIDTH_PX), px(OVERLAY_HEIGHT_PX));
    let Some(display) = display else {
        return Bounds::new(point(px(OVERLAY_MARGIN_PX), px(OVERLAY_MARGIN_PX)), size);
    };
    let db = display.bounds();
    let max_x = (db.size.width - size.width - px(OVERLAY_MARGIN_PX)).max(px(0.0));
    let max_y = (db.size.height - size.height - px(OVERLAY_MARGIN_PX)).max(px(0.0));
    let x = match corner {
        AnchorCorner::TopLeft | AnchorCorner::CenterLeft | AnchorCorner::BottomLeft => {
            db.origin.x + px(OVERLAY_MARGIN_PX)
        }
        AnchorCorner::TopCenter | AnchorCorner::Center | AnchorCorner::BottomCenter => {
            db.origin.x + (db.size.width - size.width) / 2.0
        }
        AnchorCorner::TopRight | AnchorCorner::CenterRight | AnchorCorner::BottomRight => {
            db.origin.x + max_x
        }
    };
    let y = match corner {
        AnchorCorner::TopLeft | AnchorCorner::TopCenter | AnchorCorner::TopRight => {
            db.origin.y + px(OVERLAY_MARGIN_PX)
        }
        AnchorCorner::CenterLeft | AnchorCorner::Center | AnchorCorner::CenterRight => {
            db.origin.y + (db.size.height - size.height) / 2.0
        }
        AnchorCorner::BottomLeft | AnchorCorner::BottomCenter | AnchorCorner::BottomRight => {
            db.origin.y + max_y
        }
    };
    Bounds::new(point(x, y), size)
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn layer_shell_window_options(
    corner: AnchorCorner,
    display_id: Option<DisplayId>,
) -> WindowOptions {
    let size = Size::new(px(OVERLAY_WIDTH_PX), px(OVERLAY_HEIGHT_PX));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.0), px(0.0)),
            size,
        ))),
        display_id,
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "warmon-kim-overlay".to_owned(),
            layer: Layer::Overlay,
            anchor: layer_anchor_for(corner),
            exclusive_zone: None,
            exclusive_edge: None,
            margin: Some((
                px(OVERLAY_MARGIN_PX),
                px(OVERLAY_MARGIN_PX),
                px(OVERLAY_MARGIN_PX),
                px(OVERLAY_MARGIN_PX),
            )),
            keyboard_interactivity: KeyboardInteractivity::None,
        }),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("warmon-kim-overlay".to_owned()),
        ..Default::default()
    }
}

fn popup_window_options(
    bounds: Bounds<gpui::Pixels>,
    display_id: Option<DisplayId>,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("warmon-kim-overlay".to_owned()),
        ..Default::default()
    }
}

/// Interactive floating KIM dialogue walkthrough view.
pub struct KimOverlayView {
    scroll_handle: ScrollHandle,
}

fn human_milestone_tag(flags: &[String]) -> Option<&'static str> {
    for flag in flags {
        let low = flag.to_ascii_lowercase();
        if low.ends_with("polyamorysuccess") {
            return Some("Polyamory");
        }
        if low == "isdating"
            || low.ends_with("dating")
            || low.ends_with("willdate")
            || low.ends_with("romance")
        {
            return Some("Romance");
        }
        if low.contains("flirt") && !low.contains("noflirt") && !low.contains("flirtno") {
            return Some("Flirt");
        }
    }
    None
}

impl KimOverlayView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        if let Some(store) = cx.try_global::<UiStore>().cloned() {
            cx.observe(&store.telemetry, |_, _, cx| cx.notify())
                .detach();
            cx.observe(&store.config, |_, _, cx| cx.notify()).detach();
        }
        Self {
            scroll_handle: ScrollHandle::new(),
        }
    }

    fn dispatch(cmd: AppCommand, cx: &mut Context<Self>) {
        if let Some(store) = cx.try_global::<UiStore>() {
            store.app.dispatch(cmd);
        }
    }

    fn render_active_pick(
        idx: usize,
        total: usize,
        step: &KimChoiceStep,
        theme: &WarMonTheme,
        i18n: &I18n,
    ) -> AnyElement {
        let mut kicker_parts = Vec::new();
        if total > 1 {
            kicker_parts.push(format!("{}/{total}", idx + 1));
        }
        if let Some(tag) = human_milestone_tag(&step.sets_flags) {
            kicker_parts.push(tag.to_owned());
        }
        if step.chemistry_gain > 0 {
            kicker_parts.push(format!("+{}", step.chemistry_gain));
        }

        let mut body = div()
            .flex_1()
            .min_w_0()
            .px(px(12.0))
            .py(px(11.0))
            .flex()
            .flex_col()
            .gap(px(6.0));

        if !kicker_parts.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.primary.to_gpui_rgb())
                    .child(kicker_parts.join(" · ")),
            );
        }

        body = body.child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(step.text.clone()),
        );

        if let Some(alt) = step.alternatives.first() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(i18n.tf(MsgKey::KimAltOr, &[("text", alt.text.as_str())])),
            );
        }

        for trap in step.traps.iter().take(2) {
            let note = if trap.locks_out_romance {
                format!(" {}", i18n.t(MsgKey::KimTrapLocksOutRomance))
            } else if trap.ends_early {
                format!(" {}", i18n.t(MsgKey::KimTrapEndsEarly))
            } else {
                String::new()
            };
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.palette.danger.to_gpui_rgb())
                    .child(i18n.tf(
                        MsgKey::KimAvoidPrefix,
                        &[("text", trap.text.as_str()), ("note", note.as_str())],
                    )),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .bg(theme.palette.surface.with_alpha(0.65))
            .border_b_1()
            .border_color(theme.hairline_border())
            .child(
                div()
                    .w(px(2.0))
                    .flex_shrink_0()
                    .bg(theme.palette.primary.to_gpui_rgb()),
            )
            .child(body)
            .into_any_element()
    }

    fn render_upcoming_row(
        idx: usize,
        step: &KimChoiceStep,
        is_last: bool,
        theme: &WarMonTheme,
    ) -> AnyElement {
        let mut meta_parts = Vec::new();
        if let Some(tag) = human_milestone_tag(&step.sets_flags) {
            meta_parts.push(tag.to_owned());
        }
        if step.chemistry_gain > 0 {
            meta_parts.push(format!("+{}", step.chemistry_gain));
        }

        let mut row = div()
            .w_full()
            .px(px(14.0))
            .py(px(7.0))
            .flex()
            .flex_row()
            .items_baseline()
            .gap(px(9.0));
        if !is_last {
            row = row.border_b_1().border_color(theme.hairline_border());
        }

        row = row
            .child(
                div()
                    .w(px(14.0))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(format!("{}", idx + 1)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme.palette.foreground.with_alpha(0.84))
                    .child(step.text.clone()),
            );

        if !meta_parts.is_empty() {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(meta_parts.join(" · ")),
            );
        }

        row.into_any_element()
    }

    fn render_solution(
        &self,
        sol: &KimGuideSolution,
        opacity: f32,
        theme: &WarMonTheme,
        i18n: &I18n,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let next_mode = sol.mode.toggle();
        let next_step_idx = sol.steps.iter().position(|s| !s.completed);
        let total = sol.steps.len();

        let mode_label = if sol.mode == KimOptimizeMode::RomanceAndTrust {
            i18n.t(MsgKey::KimModeRomance)
        } else if sol.avoid_romance {
            i18n.t(MsgKey::KimModePlatonic)
        } else {
            i18n.t(MsgKey::KimModeMaxChem)
        };

        let mode_btn = compact_action_button(
            "kim-overlay-mode-toggle",
            mode_label,
            None,
            if sol.mode == KimOptimizeMode::RomanceAndTrust {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Ghost
            },
            theme,
        )
        .on_click(cx.listener(move |_, _, _, cx| {
            Self::dispatch(AppCommand::SetKimOptimizeMode(next_mode), cx);
        }));

        let close_btn = icon_button(
            "kim-overlay-close",
            IconName::X,
            12.0,
            22.0,
            theme.palette.muted,
            false,
            theme,
        )
        .on_click(cx.listener(|_, _, window, cx| {
            Self::dispatch(AppCommand::DismissKimOverlay, cx);
            window.remove_window();
        }));

        let mut header_right = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .flex_shrink_0();
        if sol.completed {
            header_right = header_right.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.success.to_gpui_rgb())
                    .child(i18n.t(MsgKey::KimStatusSaved).to_owned()),
            );
        } else if sol.best_chemistry_delta > 0 {
            header_right = header_right.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.primary.to_gpui_rgb())
                    .child(format!("+{}", sol.best_chemistry_delta)),
            );
        }
        header_right = header_right.child(close_btn);

        let header = div()
            .w_full()
            .px(px(14.0))
            .py(px(9.0))
            .bg(theme.palette.surface.with_alpha(opacity))
            .border_b_1()
            .border_color(theme.hairline_border())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(9.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.palette.foreground.to_gpui_rgb())
                            .child(sol.character_name.to_ascii_uppercase()),
                    )
                    .child(mode_btn),
            )
            .child(header_right);

        let mut root = div()
            .size_full()
            .rounded(theme.radius_xs())
            .overflow_hidden()
            .bg(theme.palette.background.with_alpha(opacity))
            .border_1()
            .border_color(theme.strong_border())
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(2.0))
                    .w_full()
                    .flex_shrink_0()
                    .bg(theme.palette.primary.to_gpui_rgb()),
            )
            .child(header);

        if sol.loading {
            return root
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(i18n.t(MsgKey::KimLoading).to_owned()),
                )
                .into_any_element();
        }

        if let Some(err) = &sol.error {
            return root
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .text_xs()
                        .text_color(theme.palette.danger.to_gpui_rgb())
                        .child(err.clone()),
                )
                .into_any_element();
        }

        if sol.completed {
            let msg = if sol.best_chemistry_delta > 0 {
                let chem = sol.best_chemistry_delta.to_string();
                i18n.tf(MsgKey::KimSavedWithChem, &[("chem", chem.as_str())])
            } else {
                i18n.t(MsgKey::KimStatusSaved).to_owned()
            };
            return root
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(ui_icon(IconName::CircleCheck, 13.0, theme.palette.success))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(msg),
                        ),
                )
                .into_any_element();
        }

        if let Some(active_idx) = next_step_idx {
            root = root.child(Self::render_active_pick(
                active_idx,
                total,
                &sol.steps[active_idx],
                theme,
                i18n,
            ));

            let upcoming: Vec<(usize, &KimChoiceStep)> = sol
                .steps
                .iter()
                .enumerate()
                .skip(active_idx + 1)
                .filter(|(_, s)| !s.completed)
                .collect();

            if !upcoming.is_empty() {
                let last_pos = upcoming.len() - 1;
                let mut list = div().w_full().flex().flex_col();
                for (pos, (step_idx, step)) in upcoming.into_iter().enumerate() {
                    list = list.child(Self::render_upcoming_row(
                        step_idx,
                        step,
                        pos == last_pos,
                        theme,
                    ));
                }
                let scroll_area = div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("kim-overlay-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .child(list),
                    )
                    .child(vertical_scrollbar(&self.scroll_handle, theme, true));
                root = root.child(scroll_area);
            }
        }

        if let Some(overrides_bar) = Self::render_assumed_overrides(sol, theme, cx) {
            root = root.child(overrides_bar);
        }

        root.into_any_element()
    }

    fn render_assumed_overrides(
        sol: &KimGuideSolution,
        theme: &WarMonTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut toggleable: Vec<String> = sol.assumed_flags.clone();
        for k in sol.flag_overrides.keys() {
            if !toggleable.contains(k) {
                toggleable.push(k.clone());
            }
        }
        if toggleable.is_empty() {
            return None;
        }
        let mut row = div()
            .w_full()
            .px(px(14.0))
            .py(px(7.0))
            .border_t_1()
            .border_color(theme.hairline_border())
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0));

        for flag in toggleable {
            let is_on = sol.flag_overrides.get(&flag).copied().unwrap_or(false);
            let flag_click = flag.clone();
            row = row.child(
                div()
                    .id(format!("kim-flag-override-{flag}"))
                    .cursor_pointer()
                    .text_xs()
                    .text_color(if is_on {
                        theme.palette.success.to_gpui_rgb()
                    } else {
                        theme.palette.warning.to_gpui_rgb()
                    })
                    .hover(|s| s.text_color(theme.palette.foreground.to_gpui_rgb()))
                    .child(format!("{flag}={is_on}"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        Self::dispatch(
                            AppCommand::ToggleKimFlagOverride {
                                flag: flag_click.clone(),
                            },
                            cx,
                        );
                    })),
            );
        }
        Some(row.into_any_element())
    }
}

impl Render for KimOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx
            .try_global::<WarMonTheme>()
            .cloned()
            .unwrap_or_else(|| WarMonTheme::preset("orokin-dark"));
        let Some(store) = cx.try_global::<UiStore>().cloned() else {
            return div().into_any_element();
        };
        let tel = store.telemetry.read(cx).snapshot().clone();
        let cfg = store.config.read(cx).snapshot().clone();
        let opacity = cfg
            .overlay
            .roles
            .get(&OverlayRole::KimGuide)
            .map_or(0.94, |r| r.opacity.clamp(0.45, 1.0));

        let Some(sol) = tel.kim_overlay.solution.as_ref() else {
            return div().into_any_element();
        };
        let i18n = cx
            .try_global::<I18n>()
            .cloned()
            .unwrap_or_else(|| I18n::new(cfg.config.ui_locale.clone()));

        self.render_solution(sol, opacity, &theme, &i18n, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xrandr_and_kscreen_primary_monitor_geometry() {
        let xrandr = "Monitors: 2\n 0: +*DP-2 2560/597x1440/336+1440+496  DP-2\n 1: +DP-1 1440/597x2560/336+0+0  DP-1\n";
        assert_eq!(
            parse_xrandr_primary_geometry(xrandr),
            Some((1440, 496, 2560, 1440))
        );

        let kscreen = "\
Output: 1 DP-2 5cfacef1-7436-4164-bfdc-e45bbf166e0e
\tenabled
\tpriority 1
\tGeometry: 1440,496 2560x1440
Output: 2 DP-1 3c697a2f-f082-4b53-99ab-a76b273d276d
\tenabled
\tpriority 2
\tGeometry: 0,0 1440x2560
";
        assert_eq!(
            parse_kscreen_primary_geometry(kscreen),
            Some((1440, 496, 2560, 1440))
        );
    }
}
