//! 6-category interactive `Settings` view (`General`, `Notifications`, `Inventory`, `Overlay`,
//! `Appearance` with 1-click theme switcher & swatches, and `About` System Health matrix).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{AlertsState, AppCommand, ConfigState, TelemetryState};
use warmon_domain::{
    AnchorCorner, ContentDensity, GameDataLocale, InventorySource, KIM_CHARACTERS, KimOptimizeMode,
    KimRomanceGroup, OverlayRole,
};

use crate::components::{
    ButtonVariant, action_button, filter_chip, section_panel, status_pill,
    toggle_row as shared_toggle_row, ui_icon,
};
use crate::i18n::{I18n, MsgKey};
use crate::router::{Route, SettingsCategory};
use crate::shell::ShellRoot;
use crate::theme::{WarMonTheme, meets_wcag_aa};

fn format_game_locale(locale: GameDataLocale) -> String {
    match locale {
        GameDataLocale::Auto => "Auto".to_owned(),
        other => other.de_code().to_ascii_uppercase(),
    }
}

fn format_inventory_source(src: InventorySource) -> &'static str {
    match src {
        InventorySource::None => "Off",
        InventorySource::LiveMemory => "Live Memory",
        InventorySource::AlecaFrame => "AlecaFrame",
        InventorySource::InventoryFile => "Inventory File",
    }
}

#[allow(clippy::too_many_arguments)]
fn toggle_row(
    id: &'static str,
    title: &str,
    description: &str,
    enabled: bool,
    show_bottom_border: bool,
    theme: &WarMonTheme,
    on_toggle: impl Fn(&mut ShellRoot, &mut Context<ShellRoot>) + 'static,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    shared_toggle_row(id, title, description, enabled, show_bottom_border, theme)
        .on_click(cx.listener(move |this, _, _, cx| {
            on_toggle(this, cx);
        }))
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
                    format!(
                        "Locale: {} / {}",
                        cfg.config.ui_locale,
                        format_game_locale(cfg.config.game_data_locale)
                    ),
                    theme.palette.accent,
                )),
            )
            .child(toggle_row(
                "set-close-tray",
                "Close Window to System Tray",
                "Keep WarMon running silently in the background when the main window is closed.",
                cfg.config.close_to_tray,
                true,
                theme,
                |this, cx| this.update_config_field(|c| c.close_to_tray = !c.close_to_tray, cx),
                cx,
            ))
            .child(toggle_row(
                "set-launch-login",
                "Launch at Login",
                "Automatically start WarMon when signing into your desktop session.",
                cfg.config.launch_at_login,
                true,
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
                true,
                theme,
                |this, cx| this.update_config_field(|c| c.hide_claimable = !c.hide_claimable, cx),
                cx,
            ))
            .child(toggle_row(
                "set-hide-founder",
                "Hide Founder Mastery Items",
                "Exclude Excalibur Prime, Skana Prime, and Lato Prime from Mastery completion totals.",
                cfg.config.hide_founder_mastery_items,
                true,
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
                false,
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
                .gap(px(8.0))
                .child(
                    action_button(
                        "set-refresh-catalog",
                        "Sync Live Warframe Catalog Now",
                        Some(ui_icon(IconName::RefreshCw, 13.0, theme.palette.primary)),
                        ButtonVariant::Primary,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, _| {
                        this.dispatch(AppCommand::RefreshCatalog);
                    })),
                )
                .child(
                    action_button(
                        "set-rerun-setup",
                        "Open First-Run Setup Wizard",
                        Some(ui_icon(IconName::Compass, 13.0, theme.palette.foreground)),
                        ButtonVariant::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate(Route::Setup, cx);
                    })),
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
            true,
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
            true,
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
            false,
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
                format!("Source: {}", format_inventory_source(cfg.config.inventory_source)),
                theme.palette.primary,
            )),
        )
        .child(toggle_row(
            "set-post-eom",
            "Post-EOM Resident Heap Diffing",
            "Capture exact mission rewards from Warframe's resident heap after extraction with zero extra HTTP calls.",
            cfg.config.post_eom_heap_diff_enabled,
            true,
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
            true,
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
            false,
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
            let kim_role = cfg.overlay.roles.get(&OverlayRole::KimGuide);
            let kim_enabled = kim_role.is_none_or(|r| r.enabled);
            let kim_anchor = kim_role.map_or(AnchorCorner::TopRight, |r| r.anchor.corner);
            let kim_visible = tel.kim_overlay.visible;
            let kim_mode = cfg.config.kim_optimize_mode;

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
                    .border_color(theme.hairline_border())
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
                    ))
                    .child(if tel.kim_overlay.account_synced {
                        let count = tel.kim_overlay.account_character_count.to_string();
                        status_pill(
                            i18n.tf(MsgKey::KimFlagsSynced, &[("count", &count)]),
                            theme.palette.success,
                        )
                    } else {
                        status_pill(
                            i18n.t(MsgKey::KimFlagsSyncInventory).to_owned(),
                            theme.palette.warning,
                        )
                    }),
            )
            .child(toggle_row(
                "set-kim-overlay-enabled",
                i18n.t(MsgKey::KimSettingsTitle),
                i18n.t(MsgKey::KimSettingsDesc),
                kim_enabled,
                true,
                theme,
                |this, cx| {
                    this.update_overlay_config(
                        |ov| {
                            if let Some(role) = ov.roles.get_mut(&OverlayRole::KimGuide) {
                                role.enabled = !role.enabled;
                            }
                        },
                        cx,
                    );
                },
                cx,
            ))
            .child({
                let selected_targets = cfg.config.kim_romance_targets.clone();
                let mut rom_panel = div()
                    .p(px(14.0))
                    .border_b_1()
                    .border_color(theme.hairline_border())
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(i18n.t(MsgKey::KimSettingsRomanceTargets).to_owned()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child("Select up to one Protoframe per group (you can romance one Hex member and one Devil's Triad member concurrently). Prioritizes dating/flirt/polyamory paths for your target and keeps other members of the same group platonic."),
                            ),
                    );

                for group in KimRomanceGroup::ALL {
                    let group_selected = selected_targets.get(&group).cloned();
                    let mut group_row = div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(160.0))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(group.label()),
                        )
                        .child(
                            filter_chip(
                                format!("kim-romance-{}-none", group.short_label()),
                                "None",
                                None,
                                group_selected.is_none(),
                                theme,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_app_command(
                                    AppCommand::SetKimRomanceTarget {
                                        group,
                                        target: None,
                                    },
                                    cx,
                                );
                            })),
                        );

                    for meta in KIM_CHARACTERS
                        .iter()
                        .filter(|m| m.romance_group == Some(group))
                    {
                        let active = group_selected
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(meta.file_stem));
                        let stem = meta.file_stem.to_owned();
                        group_row = group_row.child(
                            filter_chip(
                                format!("kim-romance-{}", meta.file_stem),
                                meta.display_name,
                                None,
                                active,
                                theme,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_app_command(
                                    AppCommand::SetKimRomanceTarget {
                                        group,
                                        target: Some(stem.clone()),
                                    },
                                    cx,
                                );
                            })),
                        );
                    }

                    rom_panel = rom_panel.child(group_row);
                }

                rom_panel
            })
            .child({
                let next_mode = kim_mode.toggle();
                toggle_row(
                    "set-kim-romance-mode",
                    "KIM Romance & Trust Tie-Breaker (Fallback)",
                    "When no single Romance Target is selected, prefer trust/repair flags on Chemistry ties.",
                    kim_mode == KimOptimizeMode::RomanceAndTrust,
                    true,
                    theme,
                    move |this, cx| {
                        this.dispatch_app_command(AppCommand::SetKimOptimizeMode(next_mode), cx);
                    },
                    cx,
                )
            })
            .child({
                let mut anchor_row = div()
                    .p(px(14.0))
                    .border_b_1()
                    .border_color(theme.hairline_border())
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0));

                let mut chips = div().flex().flex_row().flex_wrap().items_center().gap(px(6.0));
                chips = chips.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .mr(px(4.0))
                        .child("KIM Overlay Corner:"),
                );
                for (id, label, corner) in [
                    ("kim-anchor-tr", "Top Right", AnchorCorner::TopRight),
                    ("kim-anchor-tl", "Top Left", AnchorCorner::TopLeft),
                    ("kim-anchor-br", "Bottom Right", AnchorCorner::BottomRight),
                    ("kim-anchor-bl", "Bottom Left", AnchorCorner::BottomLeft),
                ] {
                    chips = chips.child(
                        filter_chip(id, label, None, kim_anchor == corner, theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.update_overlay_config(
                                    move |ov| {
                                        if let Some(role) = ov.roles.get_mut(&OverlayRole::KimGuide)
                                        {
                                            role.anchor.corner = corner;
                                        }
                                    },
                                    cx,
                                );
                            }),
                        ),
                    );
                }

                let test_btn = action_button(
                    "set-kim-overlay-preview",
                    if kim_visible {
                        i18n.t(MsgKey::KimSettingsHidePreview)
                    } else {
                        i18n.t(MsgKey::KimSettingsPreview)
                    },
                    Some(if kim_visible {
                        ui_icon(IconName::X, 13.0, theme.palette.foreground)
                    } else {
                        ui_icon(IconName::Sparkles, 13.0, theme.palette.background)
                    }),
                    if kim_visible {
                        ButtonVariant::Secondary
                    } else {
                        ButtonVariant::Primary
                    },
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if kim_visible {
                        this.dispatch_app_command(AppCommand::DismissKimOverlay, cx);
                    } else {
                        this.dispatch_app_command(
                            AppCommand::PreviewKimOverlay { convo_id: None },
                            cx,
                        );
                    }
                }));

                anchor_row = anchor_row.child(chips).child(test_btn);
                anchor_row
            })
            .child({
                let selected_uuid = kim_role.and_then(|r| r.display_uuid.clone());
                let displays = crate::kim_overlay::list_connected_displays(cx);
                let mut mon_row = div()
                    .p(px(14.0))
                    .border_b_1()
                    .border_color(theme.hairline_border())
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .mr(px(4.0))
                            .child("KIM Overlay Monitor:"),
                    )
                    .child(
                        filter_chip(
                            "kim-monitor-auto",
                            "Auto (Primary)",
                            None,
                            selected_uuid.is_none(),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_overlay_config(
                                |ov| {
                                    if let Some(role) = ov.roles.get_mut(&OverlayRole::KimGuide) {
                                        role.display_uuid = None;
                                    }
                                },
                                cx,
                            );
                        })),
                    );
                for (idx, disp) in displays.into_iter().enumerate() {
                    let active = selected_uuid.as_deref() == Some(disp.uuid.as_str());
                    let uuid_click = disp.uuid.clone();
                    mon_row = mon_row.child(
                        filter_chip(
                            format!("kim-monitor-{idx}"),
                            disp.label,
                            None,
                            active,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let target_uuid = uuid_click.clone();
                            this.update_overlay_config(
                                move |ov| {
                                    if let Some(role) = ov.roles.get_mut(&OverlayRole::KimGuide) {
                                        role.display_uuid = Some(target_uuid);
                                    }
                                },
                                cx,
                            );
                        })),
                    );
                }
                mon_row
            })
            .when(cfg!(target_os = "linux"), |el| {
                let rt_active = tel.telemetry_health.real_time_status == "Active";
                let launch_opts = "PROTON_LOG=1 WINEDEBUG=-all,+debugstr %command%";
                el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_b_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                                .child("Real-Time Telemetry (Proton)"),
                                        )
                                        .child(status_pill(
                                            if rt_active {
                                                "Instant (PROTON_LOG)".to_owned()
                                            } else {
                                                "Buffered EE.log (5–20s delay)".to_owned()
                                            },
                                            if rt_active {
                                                theme.palette.success
                                            } else {
                                                theme.palette.warning
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.palette.muted.to_gpui_rgb())
                                        .child(if rt_active {
                                            "Streaming live OutputDebugString lines from steam-230410*.log."
                                        } else {
                                            "Warframe buffers EE.log on disk. For instant overlay opens & steps, set Steam Launch Options to: PROTON_LOG=1 WINEDEBUG=-all,+debugstr %command%"
                                        }),
                                ),
                        )
                        .when(!rt_active, |row| {
                            row.child(
                                action_button(
                                    "copy-proton-launch-opts",
                                    "Copy Launch Options",
                                    None,
                                    ButtonVariant::Secondary,
                                    theme,
                                )
                                .on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            launch_opts.to_owned(),
                                        ));
                                        this.show_toast(
                                            format!("Copied Steam Launch Options: {launch_opts}"),
                                            cx,
                                        );
                                    }),
                                ),
                            )
                        }),
                )
            })
            .child(toggle_row(
                "set-ocr-debug",
                "Save OCR Debug ROI Crops (Auto-Purged)",
                "Store up to 20 cropped OCR regions locally under debug/ocr/; disabling immediately purges them.",
                cfg.config.ocr_debug_images_enabled,
                !tel.overlay_health.warnings.is_empty(),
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
                        .rounded(theme.radius_md())
                        .bg(p.palette.background.to_gpui_rgb())
                        .border_1()
                        .border_color(if active {
                            theme.palette.primary.to_gpui_rgb()
                        } else {
                            p.palette.border.to_gpui_rgb()
                        })
                        .hover(|s| s.border_color(theme.strong_border()))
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
                                        .rounded(theme.radius_xs())
                                        .bg(p.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(p.palette.border.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(theme.radius_xs())
                                        .bg(p.palette.primary.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(theme.radius_xs())
                                        .bg(p.palette.accent.to_gpui_rgb()),
                                )
                                .child(
                                    div()
                                        .size(px(18.0))
                                        .rounded(theme.radius_xs())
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
                .border_color(theme.hairline_border())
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
                    filter_chip(format!("density-{lbl}"), lbl, None, active, theme).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.update_config_field(move |c| c.density = d, cx);
                        }),
                    ),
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
