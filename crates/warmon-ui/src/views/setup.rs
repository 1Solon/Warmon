//! 4-step first-run `Setup` onboarding wizard (`docs/spec/11-views-liveops-runs-settings.md §7`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{ConfigState, TelemetryState};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::theme::WarMonTheme;

pub fn render_setup_view(
    step: usize,
    cfg: &ConfigState,
    tel: &TelemetryState,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let step_titles = [
        i18n.t(MsgKey::SetupStep1),
        i18n.t(MsgKey::SetupStep2),
        i18n.t(MsgKey::SetupStep3),
        i18n.t(MsgKey::SetupStep4),
    ];

    let mut stepper = div().flex().flex_row().gap(px(8.0));
    for (idx, title) in step_titles.iter().enumerate() {
        let color = match idx.cmp(&step) {
            std::cmp::Ordering::Equal => theme.palette.primary,
            std::cmp::Ordering::Less => theme.palette.success,
            std::cmp::Ordering::Greater => theme.palette.muted,
        };
        stepper = stepper.child(pill_badge(*title, color, theme.palette.elevated));
    }

    let body = match step {
        0 => section_card(theme, i18n.t(MsgKey::SetupStep1))
            .child(div().text_xs().child(format!(
                "UI Locale: {} · Game Data Locale: {:?}",
                cfg.config.ui_locale, cfg.config.game_data_locale
            )))
            .child(div().text_xs().child(format!(
                "Theme: {} · Scale: {:.0}% · Density: {:?}",
                theme.name,
                cfg.config.ui_scale * 100.0,
                cfg.config.density
            ))),
        1 => section_card(theme, i18n.t(MsgKey::SetupStep2))
            .child(div().text_xs().child(format!(
                "Inventory Source: {:?} (Opt-in read-only — zero DLL injection, zero game-file writes)",
                cfg.config.inventory_source
            )))
            .child(div().text_xs().child(format!(
                "Live Telemetry: {} · Memory Reader: {}",
                tel.telemetry_health.real_time_status, tel.telemetry_health.memory_read_status
            ))),
        2 => section_card(theme, i18n.t(MsgKey::SetupStep3))
            .child(div().text_xs().child(format!(
                "Overlay Presentation: {} · Capture: {} · Hotkeys: {}",
                tel.overlay_health.presentation_tier,
                tel.overlay_health.capture_transport,
                tel.overlay_health.hotkey_backend
            )))
            .child(div().text_xs().child(if tel.overlay_health.ocr_assets_ready {
                "Apache-2.0 ONNX OCR assets staged and verified.".to_owned()
            } else {
                i18n.t(MsgKey::OverlayMissingAssetsHint).to_owned()
            })),
        _ => section_card(theme, i18n.t(MsgKey::SetupStep4))
            .child(
                div()
                    .text_xs()
                    .child("Quick Shortcuts: Ctrl+K Command Palette · F6 Riven Scan · F7 Interactive Unlock · F8 Relic Scan · F9 Trade +Rep"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child("You can always re-launch this wizard non-destructively from Settings -> General."),
            ),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(24.0))
        .child(
            div()
                .text_xl()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme.palette.primary.to_gpui_rgb())
                .child(i18n.t(MsgKey::SetupTitle).to_owned()),
        )
        .child(stepper)
        .child(body)
        .into_any_element()
}
