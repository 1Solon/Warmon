//! 6-category `Settings` view (`General`, `Notifications`, `Inventory`, `Overlay`, `Appearance`,
//! `About` System Health) (`docs/spec/11-views-liveops-runs-settings.md §6`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{AlertsState, ConfigState, TelemetryState};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::router::SettingsCategory;
use crate::theme::{WarMonTheme, meets_wcag_aa};

pub fn render_settings_view(
    category: SettingsCategory,
    cfg: &ConfigState,
    tel: &TelemetryState,
    alerts: &AlertsState,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    match category {
        SettingsCategory::General => section_card(theme, i18n.t(MsgKey::SettingsCatGeneral))
            .child(div().text_xs().child(format!(
                "UI Locale: {} · Game Data Locale: {:?}",
                cfg.config.ui_locale, cfg.config.game_data_locale
            )))
            .child(div().text_xs().child(format!(
                "Landing Route: {:?} · Close to Tray: {} · Launch at Login: {}",
                cfg.config.landing_route, cfg.config.close_to_tray, cfg.config.launch_at_login
            )))
            .child(div().text_xs().child(format!(
                "Hide Claimable: {} · Hide Founder Mastery Items: {} · Safe Mode: {}",
                cfg.config.hide_claimable, cfg.config.hide_founder_mastery_items, cfg.safe_mode
            )))
            .child(div().text_xs().text_color(theme.palette.muted.to_gpui_rgb()).child(format!(
                "Block Third-Party DLL Injection (Windows): {} ({})",
                cfg.config.block_dll_injection,
                i18n.t(MsgKey::SettingsRestartRequired)
            )))
            .into_any_element(),
        SettingsCategory::Notifications => {
            section_card(theme, i18n.t(MsgKey::SettingsCatNotifications))
                .child(div().text_xs().child(format!(
                    "Master Enabled: {} · Quiet Hours: {} ({}–{})",
                    cfg.config.notifications.master_enabled,
                    cfg.config.notifications.quiet_hours_enabled,
                    cfg.config.notifications.quiet_hours_start,
                    cfg.config.notifications.quiet_hours_end
                )))
                .child(div().text_xs().child(format!(
                    "Sound Mode: {:?} · Volume: {:.0}% · Respect OS DND: {}",
                    cfg.config.notifications.sound_mode,
                    cfg.config.notifications.master_volume * 100.0,
                    cfg.config.notifications.respect_os_dnd_for_audio
                )))
                .child(div().text_xs().child(format!(
                    "Configured Webhook Targets: {} / 5 (Keyring-only URLs)",
                    cfg.config.notifications.webhook_targets.len()
                )))
                .into_any_element()
        }
        SettingsCategory::Inventory => section_card(theme, i18n.t(MsgKey::SettingsCatInventory))
            .child(div().text_xs().child(format!(
                "Active Source: {:?} · Post-EOM Resident Heap Diff: {}",
                cfg.config.inventory_source, cfg.config.post_eom_heap_diff_enabled
            )))
            .child(div().text_xs().child(format!(
                "Real-Time Stream: {} · Memory Status: {}",
                tel.telemetry_health.real_time_status, tel.telemetry_health.memory_read_status
            )))
            .child(div().text_xs().child(format!(
                "WFM Auto In-Game: {} (opt-in) · Trade Auto-Close: {} (opt-in)",
                cfg.config.wfm_auto_ingame, cfg.config.wfm_auto_close_trades
            )))
            .into_any_element(),
        SettingsCategory::Overlay => {
            let mut card = section_card(theme, i18n.t(MsgKey::SettingsCatOverlay))
                .child(div().text_xs().child(format!(
                    "Presentation: {} · Capture: {} · Hotkeys: {}",
                    tel.overlay_health.presentation_tier,
                    tel.overlay_health.capture_transport,
                    tel.overlay_health.hotkey_backend
                )))
                .child(div().text_xs().child(format!(
                    "Configured Overlay Roles: {} · OCR Debug Images (ROI-only, cap 20): {}",
                    cfg.overlay.roles.len(),
                    cfg.config.ocr_debug_images_enabled
                )));
            for warn in &tel.overlay_health.warnings {
                card = card.child(pill_badge(
                    warn.clone(),
                    theme.palette.warning,
                    theme.palette.elevated,
                ));
            }
            card.into_any_element()
        }
        SettingsCategory::Appearance => {
            let ratio = theme.wcag_fg_bg_ratio();
            let ratio_str = format!("{ratio:.1}");
            let wcag_ok = meets_wcag_aa(theme.palette.foreground, theme.palette.background, false);
            let wcag_label = if wcag_ok {
                i18n.tf(MsgKey::SettingsWcagPass, &[("ratio", &ratio_str)])
            } else {
                i18n.tf(MsgKey::SettingsWcagWarn, &[("ratio", &ratio_str)])
            };
            section_card(theme, i18n.t(MsgKey::SettingsCatAppearance))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .items_center()
                        .child(div().text_xs().child(format!(
                            "Active Theme: {} ({}) · Scale: {:.0}% · Density: {:?}",
                            theme.name,
                            theme.id,
                            cfg.config.ui_scale * 100.0,
                            cfg.config.density
                        )))
                        .child(pill_badge(
                            wcag_label,
                            if wcag_ok {
                                theme.palette.success
                            } else {
                                theme.palette.warning
                            },
                            theme.palette.elevated,
                        )),
                )
                .child(div().text_xs().child(format!(
                    "Active Workspace: {} ({} named workspaces) · Restore Popouts: {}",
                    cfg.workspaces.active_workspace,
                    cfg.workspaces.named.len(),
                    cfg.workspaces.restore_popouts_on_switch
                )))
                .into_any_element()
        }
        SettingsCategory::About => div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                section_card(theme, "System Health — Telemetry & Network")
                    .child(div().text_xs().child(format!(
                        "TelemetryHealth: real_time={}, memory={}, game_running={}",
                        tel.telemetry_health.real_time_status,
                        tel.telemetry_health.memory_read_status,
                        tel.telemetry_health.game_running
                    )))
                    .child(div().text_xs().child(format!(
                        "NetworkHealth: offline={}, wfm_socket={}, queue={}",
                        tel.network_health.offline,
                        tel.network_health.wfm_socket_connected,
                        tel.network_health.hydration_queue_depth
                    ))),
            )
            .child(
                section_card(theme, "System Health — Overlay & Notifications")
                    .child(div().text_xs().child(format!(
                        "OverlayHealth: tier={}, capture={}, hotkeys={}, ocr_assets={}",
                        tel.overlay_health.presentation_tier,
                        tel.overlay_health.capture_transport,
                        tel.overlay_health.hotkey_backend,
                        tel.overlay_health.ocr_assets_ready
                    )))
                    .child(div().text_xs().child(format!(
                        "NotificationHealth: native={}, audio={}, keyring={}, gate={}",
                        alerts.health.native_backend,
                        alerts.health.audio_backend,
                        alerts.health.keyring_status,
                        alerts.health.active_gate_state
                    ))),
            )
            .child(
                section_card(theme, "Profile & Diagnostics")
                    .child(div().text_xs().child(format!(
                        "Data Dir (scrubbed): {} · WarMon v{}",
                        cfg.data_dir_display,
                        env!("CARGO_PKG_VERSION")
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child("Licensing: 100% Permissive / Apache-2.0 (zero AGPL/GPL crates or models)."),
                    ),
            )
            .into_any_element(),
    }
}
