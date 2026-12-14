//! `Missions` view: KPI strip, `Latest Mission` hero card, and dense Mission Log.

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, ConfigState, RunsState};

use crate::components::{
    empty_state, format_compact, format_int, game_icon, kpi_card_with_icon, page_header_with_icon,
    section_panel, status_pill, table_row_shell,
};
use crate::i18n::{I18n, MsgKey};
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

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_missions",
            IconName::Crosshair,
            22.0,
            theme.palette.primary,
        ),
        "Missions",
        "Zero-extra-HTTP post-EOM reward diffs and mission farming totals",
        Some(status_pill(mode_label, theme.palette.accent)),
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
        Some(latest) => section_panel(
            theme,
            IconName::Sparkles,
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
                        .gap(px(8.0))
                        .child(status_pill(
                            format!("+{} Credits", format_int(latest.credits_gained)),
                            theme.semantic.currency_credits,
                        ))
                        .child(status_pill(
                            format!("+{} Endo", format_int(latest.endo_gained)),
                            theme.semantic.currency_endo,
                        )),
                ),
        ),
        None => section_panel(theme, IconName::Sparkles, "Latest Mission", None).child(
            empty_state(
                IconName::Crosshair,
                "No Missions Recorded Yet",
                "Complete a non-hub mission in Warframe while Live Memory is active to capture exact reward diffs.",
                theme,
            ),
        ),
    };

    let mut log_panel = section_panel(
        theme,
        IconName::Layers,
        format!("Mission Log ({})", runs.mission_runs.len()),
        None,
    );
    if runs.mission_runs.is_empty() {
        log_panel = log_panel.child(
            div()
                .p(px(14.0))
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("Completed missions will appear here chronologically."),
        );
    } else {
        for (idx, run) in runs.mission_runs.iter().take(40).enumerate() {
            log_panel = log_panel.child(
                table_row_shell(idx, theme)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!(
                                "{} — {}",
                                run.location.as_deref().unwrap_or("Mission"),
                                run.mission_type.as_deref().unwrap_or("Standard")
                            )),
                    )
                    .child(status_pill(
                        format!("+{} cr", format_int(run.credits_gained)),
                        theme.semantic.currency_credits,
                    ))
                    .child(status_pill(
                        format!("+{} Endo", format_int(run.endo_gained)),
                        theme.semantic.currency_endo,
                    ))
                    .child(status_pill(
                        format!("{} items", run.items.len()),
                        theme.palette.muted,
                    )),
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
