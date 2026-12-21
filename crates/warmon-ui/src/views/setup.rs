//! 4-step first-run `Setup` onboarding wizard (`docs/spec/11-views-liveops-runs-settings.md §7`).

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px};
use gpui_kit::assets::IconName;
use warmon_app::{ConfigState, TelemetryState};
use warmon_domain::{ContentDensity, GameDataLocale, InventorySource};

use crate::components::{section_panel, status_pill, view_header};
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

    let mut stepper = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for (idx, title) in step_titles.iter().enumerate() {
        let color = match idx.cmp(&step) {
            std::cmp::Ordering::Equal => theme.palette.primary,
            std::cmp::Ordering::Less => theme.palette.success,
            std::cmp::Ordering::Greater => theme.palette.muted,
        };
        stepper = stepper.child(status_pill(format!("{}. {title}", idx + 1), color));
    }

    let game_locale_label = match cfg.config.game_data_locale {
        GameDataLocale::Auto => "Auto".to_owned(),
        other => other.de_code().to_ascii_uppercase(),
    };
    let density_label = match cfg.config.density {
        ContentDensity::Compact => "Compact",
        ContentDensity::Comfortable => "Comfortable",
    };
    let inv_source_label = match cfg.config.inventory_source {
        InventorySource::None => "Off",
        InventorySource::LiveMemory => "Live Memory",
        InventorySource::AlecaFrame => "AlecaFrame",
        InventorySource::InventoryFile => "Inventory File",
    };

    let body = match step {
        0 => section_panel(theme, IconName::Palette, i18n.t(MsgKey::SetupStep1), None).child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_xs()
                .child(format!(
                    "UI Locale: {} · Game Data Locale: {game_locale_label}",
                    cfg.config.ui_locale
                ))
                .child(format!(
                    "Active Theme: {} · Scale: {:.0}% · Density: {density_label}",
                    theme.name,
                    cfg.config.ui_scale * 100.0
                )),
        ),
        1 => section_panel(theme, IconName::Package, i18n.t(MsgKey::SetupStep2), None).child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_xs()
                .child(format!(
                    "Active Inventory Source: {inv_source_label} (strictly opt-in read-only — zero DLL injection, zero game-file writes)"
                ))
                .child(
                    div()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!(
                            "Live Telemetry: {} · Memory Reader: {}",
                            tel.telemetry_health.real_time_status,
                            tel.telemetry_health.memory_read_status
                        )),
                ),
        ),
        2 => section_panel(theme, IconName::Layers, i18n.t(MsgKey::SetupStep3), None).child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_xs()
                .child(format!(
                    "Overlay Presentation: {} · Capture: {} · Hotkeys: {}",
                    tel.overlay_health.presentation_tier,
                    tel.overlay_health.capture_transport,
                    tel.overlay_health.hotkey_backend
                ))
                .child(if tel.overlay_health.ocr_assets_ready {
                    status_pill(
                        "Apache-2.0 ONNX OCR assets staged and SHA-256 verified",
                        theme.palette.success,
                    )
                } else {
                    status_pill(
                        i18n.t(MsgKey::OverlayMissingAssetsHint),
                        theme.palette.warning,
                    )
                }),
        ),
        _ => section_panel(theme, IconName::CircleCheck, i18n.t(MsgKey::SetupStep4), None).child(
            div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .text_xs()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Quick Shortcuts: Ctrl+K Command Palette · F6 Riven Scan · F7 Interactive Unlock · F8 Relic Scan · F9 Trade +Rep"),
                )
                .child(
                    div()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("You can always re-launch this wizard non-destructively from Settings / General."),
                ),
        ),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .max_w(px(820.0))
        .child(view_header(i18n.t(MsgKey::SetupTitle), None, theme))
        .child(stepper)
        .child(body)
        .into_any_element()
}
