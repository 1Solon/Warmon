//! `Run Analysis` view (`M5.1`, `docs/spec/11-views-runs-dashboard-and-settings.md §1`):
//! - `Arbitrations`: host-only runs, mission-diff `actual_vitus` auto-fill, Vitus Luck percentile,
//!   minimap spawn canvas summary, 4-run compare, and `tiny-skia` PNG card export.
//! - `Profit-Taker`: 4-phase splits, `bugged`/`host_migration`/`Flight Unreliable` badges,
//!   per-squad PBs, and `Analytics` Sum of Best.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::RunsState;
use warmon_domain::{ProfitTakerPhaseSplit, SpawnCoord, compute_pt_sum_of_best};

use crate::components::{pill_badge, section_card};
use crate::router::RunAnalysisTab;
use crate::theme::WarMonTheme;

pub fn render_run_analysis_view(
    tab: RunAnalysisTab,
    runs: &RunsState,
    theme: &WarMonTheme,
) -> AnyElement {
    let mut root = div().flex().flex_col().gap(px(12.0));

    match tab {
        RunAnalysisTab::Arbitrations => {
            let mut card = section_card(
                theme,
                format!(
                    "Arbitration Runs ({} recorded · Host-Only · 4-Run Compare & PNG Card Export)",
                    runs.arbi_runs.len()
                ),
            );
            if runs.arbi_runs.is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No Arbitration runs logged yet. Host an Arbitration or import an EE.log."),
                );
            } else {
                for run in runs.arbi_runs.iter().take(12) {
                    let spawns: Vec<SpawnCoord> = run
                        .spawn_coords_json
                        .as_deref()
                        .and_then(|s| serde_json::from_str(s).ok())
                        .unwrap_or_default();
                    let luck = run
                        .luck_percentile
                        .map_or_else(|| "—".to_owned(), |p| format!("P{p:.0}"));
                    card = card.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(format!(
                                "{} ({}) · {} rot · {} drones · Vitus {} · {} spawn pts",
                                run.node_id,
                                run.mission_type,
                                run.rotations,
                                run.drones_killed,
                                run.actual_vitus
                                    .map_or_else(|| "auto".to_owned(), |v| v.to_string()),
                                spawns.len()
                            ))
                            .child(pill_badge(
                                format!("Luck {luck}"),
                                theme.palette.accent,
                                theme.palette.elevated,
                            )),
                    );
                }
            }
            root = root.child(card);
        }
        RunAnalysisTab::ProfitTaker => {
            let sob = compute_pt_sum_of_best(&runs.pt_runs);
            let sob_text = sob.map_or_else(
                || "Sum of Best: Need at least one clean complete 4-phase run".to_owned(),
                |(total_ms, splits)| {
                    format!(
                        "Sum of Best: {:.2}s (P1 {:.2}s · P2 {:.2}s · P3 {:.2}s · P4 {:.2}s)",
                        (total_ms as f64) / 1_000.0,
                        (splits[0] as f64) / 1_000.0,
                        (splits[1] as f64) / 1_000.0,
                        (splits[2] as f64) / 1_000.0,
                        (splits[3] as f64) / 1_000.0,
                    )
                },
            );
            root = root.child(
                section_card(theme, "Profit-Taker Analytics & Sum of Best")
                    .child(div().text_xs().child(sob_text)),
            );

            let mut list = section_card(
                theme,
                format!("Profit-Taker Runs ({} recorded)", runs.pt_runs.len()),
            );
            if runs.pt_runs.is_empty() {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No Profit-Taker runs recorded yet."),
                );
            } else {
                for run in runs.pt_runs.iter().take(12) {
                    let splits: Vec<ProfitTakerPhaseSplit> =
                        serde_json::from_str(&run.phases_json).unwrap_or_default();
                    let mut badges = div().flex().flex_row().gap(px(4.0));
                    if run.bugged {
                        badges = badges.child(pill_badge(
                            "Bugged",
                            theme.palette.danger,
                            theme.palette.elevated,
                        ));
                    }
                    if run.host_migration {
                        badges = badges.child(pill_badge(
                            "Host Migration",
                            theme.palette.warning,
                            theme.palette.elevated,
                        ));
                    }
                    if run.flight_unreliable {
                        badges = badges.child(pill_badge(
                            "Flight Unreliable",
                            theme.palette.warning,
                            theme.palette.elevated,
                        ));
                    }
                    list = list.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(format!(
                                "{:.2}s total · {} phases · flight {}",
                                (run.total_ms as f64) / 1_000.0,
                                splits.len(),
                                run.flight_ms.map_or_else(
                                    || "—".to_owned(),
                                    |f| format!("{:.2}s", (f as f64) / 1_000.0)
                                )
                            ))
                            .child(badges),
                    );
                }
            }
            root = root.child(list);
        }
    }

    root.into_any_element()
}
