//! `Missions` view: status strip, `Latest Mission` hero, `Period Totals`, and mission log
//! (`docs/spec/11-views-liveops-runs-settings.md §4`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{ConfigState, RunsState};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::theme::WarMonTheme;

pub fn render_missions_view(
    runs: &RunsState,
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

    let status_strip = section_card(theme, "Mission Tracking Status").child(
        div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .child(pill_badge(
                mode_label,
                theme.palette.accent,
                theme.palette.elevated,
            ))
            .child(div().text_xs().child(format!(
                "Recorded Missions: {} · Total Credits: {} · Total Endo: {}",
                runs.mission_runs.len(),
                total_credits,
                total_endo
            ))),
    );

    let latest_card = match runs.mission_runs.first() {
        Some(latest) => section_card(theme, "Latest Mission")
            .child(div().text_xs().child(format!(
                "{} @ {} — +{} Credits, +{} Endo, {} loot stacks",
                latest.mission_type.as_deref().unwrap_or("Mission"),
                latest.location.as_deref().unwrap_or("Unknown"),
                latest.credits_gained,
                latest.endo_gained,
                latest.items.len()
            )))
            .child(if latest.is_approximate {
                pill_badge(
                    i18n.t(MsgKey::MissionsApproximate),
                    theme.palette.warning,
                    theme.palette.elevated,
                )
            } else {
                pill_badge(
                    "Exact Post-EOM Diff",
                    theme.palette.success,
                    theme.palette.elevated,
                )
            }),
        None => section_card(theme, "Latest Mission").child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No completed non-hub missions recorded yet."),
        ),
    };

    let mut log_card = section_card(theme, "Mission Log");
    for run in runs.mission_runs.iter().take(30) {
        log_card = log_card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(format!(
                    "{} ({})",
                    run.location.as_deref().unwrap_or("Mission"),
                    run.mission_type.as_deref().unwrap_or("Standard")
                )))
                .child(div().text_xs().child(format!(
                    "+{}cr · +{} Endo · {} items",
                    run.credits_gained,
                    run.endo_gained,
                    run.items.len()
                ))),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(status_strip)
        .child(latest_card)
        .child(log_card)
        .into_any_element()
}
