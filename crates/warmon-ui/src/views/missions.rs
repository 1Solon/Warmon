//! `Missions` view: KPI strip, `Latest Mission` hero card, and dense Mission Log.

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, ConfigState, RunsState};
use warmon_domain::NavEntry;

use crate::components::{
    currency_readout, empty_state_with_icon, format_compact, format_int, game_icon, header_stat,
    header_stats_row, kpi_card_with_icon, section_panel_with_icon, status_pill, table_row_shell,
    view_header,
};
use crate::i18n::{I18n, MsgKey};
use crate::nav::nav_icon;
use crate::theme::WarMonTheme;

pub fn render_missions_view(
    runs: &RunsState,
    catalog: &CatalogState,
    cfg: &ConfigState,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let mode_label = match cfg.config.inventory_source {
        warmon_domain::InventorySource::LiveMemory if cfg.config.post_eom_heap_diff_enabled => {
            "Live Post-EOM Heap Diff"
        }
        warmon_domain::InventorySource::None => "Disabled",
        _ => "Fallback: Next Sync",
    };

    let total_credits: i64 = runs.mission_runs.iter().map(|r| r.credits_gained).sum();
    let total_endo: i64 = runs.mission_runs.iter().map(|r| r.endo_gained).sum();

    let header = view_header(
        "Missions",
        Some(
            header_stats_row()
                .child(header_stat(
                    None,
                    "Tracking Mode",
                    mode_label,
                    theme.palette.primary,
                    theme,
                ))
                .into_any_element(),
        ),
        theme,
    );

    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "nav_missions",
                IconName::Crosshair,
                18.0,
                theme.palette.primary,
            ),
            "RECORDED MISSIONS",
            runs.mission_runs.len().to_string(),
            "Non-hub completed runs",
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "credits",
                IconName::Coins,
                18.0,
                theme.semantic.currency_credits,
            ),
            "CREDITS EARNED",
            format_compact(total_credits),
            format!("{} exact", format_int(total_credits)),
            theme.semantic.currency_credits,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "endo",
                IconName::Zap,
                18.0,
                theme.semantic.currency_endo,
            ),
            "ENDO EARNED",
            format_compact(total_endo),
            format!("{} exact", format_int(total_endo)),
            theme.semantic.currency_endo,
            theme,
        ));

    let latest_panel = match runs.mission_runs.first() {
        Some(latest) => section_panel_with_icon(
            theme,
            nav_icon(catalog, NavEntry::Missions, 16.0, theme.palette.primary),
            "Latest Mission",
            Some(if latest.is_approximate {
                status_pill(i18n.t(MsgKey::MissionsApproximate), theme.palette.warning)
            } else {
                status_pill("Exact Post-EOM Diff", theme.palette.success)
            }),
        )
        .child(
            div()
                .p(px(14.0))
                .flex()
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(format!(
                                    "{} @ {}",
                                    latest.mission_type.as_deref().unwrap_or("Mission"),
                                    latest.location.as_deref().unwrap_or("Unknown")
                                )),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(format!("{} distinct loot stacks captured", latest.items.len())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(14.0))
                        .child(currency_readout(
                            catalog,
                            "credits",
                            IconName::Coins,
                            format!("+{}", format_int(latest.credits_gained)),
                            theme.semantic.currency_credits,
                            theme.semantic.currency_credits,
                            14.0,
                        ))
                        .child(currency_readout(
                            catalog,
                            "endo",
                            IconName::Zap,
                            format!("+{}", format_int(latest.endo_gained)),
                            theme.semantic.currency_endo,
                            theme.semantic.currency_endo,
                            14.0,
                        )),
                ),
        ),
        None => section_panel_with_icon(
            theme,
            nav_icon(catalog, NavEntry::Missions, 16.0, theme.palette.primary),
            "Latest Mission",
            None,
        )
        .child(empty_state_with_icon(
            nav_icon(catalog, NavEntry::Missions, 22.0, theme.palette.muted),
            "No Missions Recorded Yet",
            "Complete a non-hub mission in Warframe while Live Memory is active to capture exact reward diffs.",
            theme,
        )),
    };

    let mut log_panel = section_panel_with_icon(
        theme,
        nav_icon(catalog, NavEntry::Missions, 16.0, theme.palette.primary),
        format!("Mission Log ({})", runs.mission_runs.len()),
        None,
    );
    if runs.mission_runs.is_empty() {
        log_panel = log_panel.child(empty_state_with_icon(
            nav_icon(catalog, NavEntry::Missions, 22.0, theme.palette.muted),
            "No Completed Runs",
            "Completed missions will appear here chronologically.",
            theme,
        ));
    } else {
        for (idx, run) in runs.mission_runs.iter().take(40).enumerate() {
            log_panel = log_panel.child(
                table_row_shell(idx, theme)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.palette.foreground.to_gpui_rgb())
                            .child(format!(
                                "{} — {}",
                                run.location.as_deref().unwrap_or("Mission"),
                                run.mission_type.as_deref().unwrap_or("Standard")
                            )),
                    )
                    .child(currency_readout(
                        catalog,
                        "credits",
                        IconName::Coins,
                        format!("+{}", format_int(run.credits_gained)),
                        theme.semantic.currency_credits,
                        theme.semantic.currency_credits,
                        13.0,
                    ))
                    .child(currency_readout(
                        catalog,
                        "endo",
                        IconName::Zap,
                        format!("+{}", format_int(run.endo_gained)),
                        theme.semantic.currency_endo,
                        theme.semantic.currency_endo,
                        13.0,
                    ))
                    .child(
                        div()
                            .w(px(64.0))
                            .text_right()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(format!("{} items", run.items.len())),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .child(kpis)
        .child(latest_panel)
        .child(log_panel)
        .into_any_element()
}
