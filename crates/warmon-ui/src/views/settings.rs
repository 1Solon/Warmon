//! 6-category interactive `Settings` view (`General`, `Notifications`, `Inventory`, `Overlay`,
//! `Appearance` with 1-click theme switcher & swatches, and `About` System Health matrix).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{AlertsState, AppCommand, ConfigState, TelemetryState};
use warmon_domain::ContentDensity;

use crate::components::{section_panel, status_pill, ui_icon};
use crate::i18n::{I18n, MsgKey};
use crate::router::{Route, SettingsCategory};
use crate::shell::ShellRoot;
use crate::theme::{WarMonTheme, meets_wcag_aa};

fn toggle_row(
    id: &'static str,
    title: &str,
    description: &str,
    enabled: bool,
    theme: &WarMonTheme,
    on_toggle: impl Fn(&mut ShellRoot, &mut Context<ShellRoot>) + 'static,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(11.0))
        .border_b_1()
        .border_color(theme.palette.border.with_alpha(0.5))
        .hover(|s| s.bg(theme.palette.elevated.to_gpui_rgb()))
        .on_click(cx.listener(move |this, _, _, cx| {
            on_toggle(this, cx);
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(description.to_owned()),
                ),
        )
        .child(
            // Sleek pill switch indicator
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .w(px(38.0))
                .h(px(20.0))
                .px(px(2.0))
                .rounded(px(999.0))
                .bg(if enabled {
                    theme.palette.primary.to_gpui_rgb()
                } else {
                    theme.palette.elevated.to_gpui_rgb()
                })
                .border_1()
                .border_color(if enabled {
                    theme.palette.primary.to_gpui_rgb()
                } else {
                    theme.palette.border.to_gpui_rgb()
                })
                .child(if enabled {
                    div().w(px(14.0)).into_any_element()
                } else {
                    div()
                        .size(px(14.0))
                        .rounded(px(999.0))
                        .bg(theme.palette.muted.to_gpui_rgb())
                        .into_any_element()
                })
                .child(if enabled {
                    div()
                        .size(px(14.0))
                        .rounded(px(999.0))
                        .bg(theme.palette.background.to_gpui_rgb())
                        .into_any_element()
                } else {
                    div().w(px(14.0)).into_any_element()
                }),
        )
        .into_any_element()
}

pub fn render_settings_view(
    category: SettingsCategory,
    cfg: &ConfigState,
    tel: &TelemetryState,
    alerts: &AlertsState,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    match category {
        SettingsCategory::General => {
            let panel = section_panel(
                theme,
                IconName::Settings,
                i18n.t(MsgKey::SettingsCatGeneral),
                Some(status_pill(
                    format!("Locale: {} / {:?}", cfg.config.ui_locale, cfg.config.game_data_locale),
                    theme.palette.accent,
                )),
            )
            .child(toggle_row(
                "set-close-tray",
                "Close Window to System Tray",
                "Keep WarMon running silently in the background when the main window is closed.",
                cfg.config.close_to_tray,
                theme,
                |this, cx| this.update_config_field(|c| c.close_to_tray = !c.close_to_tray, cx),
                cx,
            ))
            .child(toggle_row(
                "set-launch-login",
                "Launch at Login",
                "Automatically start WarMon when signing into your desktop session.",
                cfg.config.launch_at_login,
                theme,
                |this, cx| {
                    this.update_config_field(|c| c.launch_at_login = !c.launch_at_login, cx);
                },
                cx,
            ))
            .child(toggle_row(
                "set-hide-claimable",
                "Hide Claimable Foundry Items",
                "Only show actively crafting blueprints in Foundry In-Progress list.",
                cfg.config.hide_claimable,
                theme,
                |this, cx| this.update_config_field(|c| c.hide_claimable = !c.hide_claimable, cx),
                cx,
            ))
            .child(toggle_row(
                "set-hide-founder",
                "Hide Founder Mastery Items",
                "Exclude Excalibur Prime, Skana Prime, and Lato Prime from Mastery completion totals.",
                cfg.config.hide_founder_mastery_items,
                theme,
                |this, cx| {
                    this.update_config_field(
                        |c| c.hide_founder_mastery_items = !c.hide_founder_mastery_items,
                        cx,
                    );
                },
                cx,
            ))
            .child(toggle_row(
                "set-block-dll",
                "Block Third-Party DLL Injection (Windows)",
                &format!(
                    "Applies SetProcessMitigationPolicy on startup ({}).",
                    i18n.t(MsgKey::SettingsRestartRequired)
                ),
                cfg.config.block_dll_injection,
                theme,
                |this, cx| {
                    this.update_config_field(
                        |c| c.block_dll_injection = !c.block_dll_injection,
                        cx,
                    );
                },
                cx,
            ));

            let actions = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(
                    div()
                        .id("set-refresh-catalog")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.palette.primary.with_alpha(0.18))
                        .border_1()
                        .border_color(theme.palette.primary.with_alpha(0.45))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .on_click(cx.listener(|this, _, _, _| {
                            this.dispatch(AppCommand::RefreshCatalog);
                        }))
                        .child(ui_icon(IconName::RefreshCw, 13.0, theme.palette.primary))
                        .child("Sync Live Warframe Catalog Now"),
                )
                .child(
                    div()
                        .id("set-rerun-setup")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .border_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(Route::Setup, cx);
                        }))
                        .child(ui_icon(IconName::Compass, 13.0, theme.palette.accent))
                        .child("Open First-Run Setup Wizard"),
                );

            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(panel)
                .child(actions)
                .into_any_element()
        }
        SettingsCategory::Notifications => section_panel(
            theme,
            IconName::Bell,
            i18n.t(MsgKey::SettingsCatNotifications),
            Some(status_pill(
                format!(
                    "Volume {:.0}% · {} Webhooks",
                    cfg.config.notifications.master_volume * 100.0,
                    cfg.config.notifications.webhook_targets.len()
                ),
                theme.palette.accent,
            )),
        )
        .child(toggle_row(
            "set-notif-master",
            "Master Notifications Enabled",
            "Enable native desktop toasts, audio chimes, and Discord webhooks.",
            cfg.config.notifications.master_enabled,
            theme,
            |this, cx| {
                this.update_config_field(
                    |c| c.notifications.master_enabled = !c.notifications.master_enabled,
                    cx,
                );
            },
            cx,
        ))
        .child(toggle_row(
            "set-notif-quiet",
            "Quiet Hours",
            &format!(
                "Silence desktop toasts and audio between {} and {} local time.",
                cfg.config.notifications.quiet_hours_start,
                cfg.config.notifications.quiet_hours_end
            ),
            cfg.config.notifications.quiet_hours_enabled,
            theme,
            |this, cx| {
                this.update_config_field(
                    |c| c.notifications.quiet_hours_enabled = !c.notifications.quiet_hours_enabled,
                    cx,
                );
            },
            cx,
        ))
        .child(toggle_row(
            "set-notif-dnd",
            "Respect OS Focus Assist / Do Not Disturb",
            "Suppress built-in and custom audio alerts while Windows Focus Assist is active.",
            cfg.config.notifications.respect_os_dnd_for_audio,
            theme,
            |this, cx| {
                this.update_config_field(
                    |c| {
                        c.notifications.respect_os_dnd_for_audio =
                            !c.notifications.respect_os_dnd_for_audio;
                    },
                    cx,
                );
            },
            cx,
        ))
        .into_any_element(),
        SettingsCategory::Inventory => section_panel(
            theme,
            IconName::Package,
            i18n.t(MsgKey::SettingsCatInventory),
            Some(status_pill(
                format!("Source: {:?}", cfg.config.inventory_source),
                theme.palette.primary,
            )),
        )
        .child(toggle_row(
            "set-post-eom",
            "Post-EOM Resident Heap Diffing",
            "Capture exact mission rewards from Warframe's resident heap after extraction with zero extra HTTP calls.",
            cfg.config.post_eom_heap_diff_enabled,
            theme,
            |this, cx| {
                this.update_config_field(
                    |c| c.post_eom_heap_diff_enabled = !c.post_eom_heap_diff_enabled,
                    cx,
                );
            },
            cx,
        ))
        .child(toggle_row(
            "set-wfm-auto-ingame",
            "WFM Auto In-Game Presence (Opt-In)",
            "Automatically set your warframe.market status to In-Game when Warframe is running.",
            cfg.config.wfm_auto_ingame,
            theme,
            |this, cx| {
                this.update_config_field(|c| c.wfm_auto_ingame = !c.wfm_auto_ingame, cx);
            },
            cx,
        ))
        .child(toggle_row(
            "set-wfm-auto-close",
            "WFM Trade Auto-Close (Opt-In)",
            "Automatically decrement or close matching WFM orders after a confirmed in-game trade.",
            cfg.config.wfm_auto_close_trades,
            theme,
            |this, cx| {
                this.update_config_field(
                    |c| c.wfm_auto_close_trades = !c.wfm_auto_close_trades,
                    cx,
                );
            },
            cx,
        ))
        .into_any_element(),
        SettingsCategory::Overlay => {
            let mut panel = section_panel(
                theme,
                IconName::Layers,
                i18n.t(MsgKey::SettingsCatOverlay),
                Some(status_pill(
                    tel.overlay_health.presentation_tier.clone(),
                    theme.palette.accent,
                )),
            )
            .child(
                div()
                    .p(px(14.0))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(theme.palette.border.with_alpha(0.5))
                    .child(status_pill(
                        format!("Capture: {}", tel.overlay_health.capture_transport),
                        theme.palette.primary,
                    ))
                    .child(status_pill(
                        format!("Hotkeys: {}", tel.overlay_health.hotkey_backend),
                        theme.palette.accent,
                    ))
                    .child(status_pill(
                        format!("{} Overlay Roles", cfg.overlay.roles.len()),
                        theme.palette.muted,
                    )),
            )
            .child(toggle_row(
                "set-ocr-debug",
                "Save OCR Debug ROI Crops (Auto-Purged)",
                "Store up to 20 cropped OCR regions locally under debug/ocr/; disabling immediately purges them.",
                cfg.config.ocr_debug_images_enabled,
                theme,
                |this, cx| {
                    this.update_config_field(
                        |c| c.ocr_debug_images_enabled = !c.ocr_debug_images_enabled,
                        cx,
                    );
                },
                cx,
            ));

            for warn in &tel.overlay_health.warnings {
                panel = panel.child(
                    div()
                        .p(px(12.0))
                        .child(status_pill(warn.clone(), theme.palette.warning)),
                );
            }
            panel.into_any_element()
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

            let mut presets_grid = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .p(px(14.0));
            for preset_id in WarMonTheme::PRESET_IDS {
                let p = WarMonTheme::preset(preset_id);
                let active = theme.id == preset_id;
                presets_grid = presets_grid.child(
                    div()
                        .id(format!("theme-preset-{preset_id}"))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .w(px(210.0))
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(p.palette.background.to_gpui_rgb())
                        .border_2()
                        .border_color(if active {
                            theme.palette.primary.to_gpui_rgb()
                        } else {
                            p.palette.border.to_gpui_rgb()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_theme_preset(preset_id, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.palette.foreground.to_gpui_rgb())
                                        .child(p.name.clone()),
                                )
                                .child(if active {
                                    ui_icon(IconName::CircleCheck, 14.0, p.palette.primary)
                                } else {
                                    div().into_any_element()
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(px(4.0))
                                        .bg(p.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(p.palette.border.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(px(4.0))
                                        .bg(p.palette.primary.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(px(4.0))
                                        .bg(p.palette.accent.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(px(4.0))
                                        .bg(p.palette.success.to_gpui_rgb()),
                                ),
                        ),
                );
            }

            let mut density_row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(10.0))
                .border_t_1()
                .border_color(theme.palette.border.with_alpha(0.5))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Layout Density:"),
                );
            for (d, lbl) in [
                (ContentDensity::Compact, "Compact"),
                (ContentDensity::Comfortable, "Comfortable"),
            ] {
                let active = cfg.config.density == d;
                density_row = density_row.child(
                    div()
                        .id(format!("density-{lbl}"))
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(if active {
                            theme.palette.primary.with_alpha(0.18)
                        } else {
                            theme.palette.elevated.to_hsla()
                        })
                        .border_1()
                        .border_color(if active {
                            theme.palette.primary.with_alpha(0.45)
                        } else {
                            theme.palette.border.to_hsla()
                        })
                        .text_xs()
                        .text_color(if active {
                            theme.palette.primary.to_gpui_rgb()
                        } else {
                            theme.palette.foreground.to_gpui_rgb()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_config_field(|c| c.density = d, cx);
                        }))
                        .child(lbl),
                );
            }

            section_panel(
                theme,
                IconName::Palette,
                i18n.t(MsgKey::SettingsCatAppearance),
                Some(status_pill(
                    wcag_label,
                    if wcag_ok {
                        theme.palette.success
                    } else {
                        theme.palette.warning
                    },
                )),
            )
            .child(presets_grid)
            .child(density_row)
            .into_any_element()
        }
        SettingsCategory::About => div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        section_panel(theme, IconName::Cpu, "Telemetry & Network Health", None)
                            .flex_1()
                            .min_w(px(300.0))
                            .child(
                                div()
                                    .p(px(14.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .text_xs()
                                    .child(format!(
                                        "Game Running: {} · Real-Time: {}",
                                        tel.telemetry_health.game_running,
                                        tel.telemetry_health.real_time_status
                                    ))
                                    .child(format!(
                                        "Memory Reader: {}",
                                        tel.telemetry_health.memory_read_status
                                    ))
                                    .child(format!(
                                        "Network Offline: {} · WFM Socket: {}",
                                        tel.network_health.offline,
                                        tel.network_health.wfm_socket_connected
                                    )),
                            ),
                    )
                    .child(
                        section_panel(theme, IconName::Layers, "Overlay & Notifications Health", None)
                            .flex_1()
                            .min_w(px(300.0))
                            .child(
                                div()
                                    .p(px(14.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .text_xs()
                                    .child(format!(
                                        "Presentation: {} · Capture: {}",
                                        tel.overlay_health.presentation_tier,
                                        tel.overlay_health.capture_transport
                                    ))
                                    .child(format!(
                                        "Hotkeys: {} · OCR Assets Ready: {}",
                                        tel.overlay_health.hotkey_backend,
                                        tel.overlay_health.ocr_assets_ready
                                    ))
                                    .child(format!(
                                        "Native Toast: {} · Audio: {} · Gate: {}",
                                        alerts.health.native_backend,
                                        alerts.health.audio_backend,
                                        alerts.health.active_gate_state
                                    )),
                            ),
                    ),
            )
            .child(
                section_panel(theme, IconName::Info, "WarMon Desktop", None).child(
                    div()
                        .p(px(14.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .text_xs()
                        .child(format!(
                            "Version v{} · Profile Data Dir (scrubbed): {}",
                            env!("CARGO_PKG_VERSION"),
                            cfg.data_dir_display
                        ))
                        .child(
                            div()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child("100% Native Rust + GPUI · Permissive / Apache-2.0 stack (zero AGPL/GPL crates or models)."),
                        ),
                ),
            )
            .into_any_element(),
    }
}
