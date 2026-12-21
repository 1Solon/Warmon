//! `Run Analysis` view (`M5.1`): Host-only Arbitration Runs (Vitus Luck, spawn coords) &
//! Profit-Taker 4-phase splits + Sum of Best analytics.

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div, px};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, RunsState};
use warmon_domain::{NavEntry, ProfitTakerPhaseSplit, SpawnCoord, compute_pt_sum_of_best};

use crate::components::{
    empty_state_with_icon, game_icon, kpi_card_with_icon, section_panel_with_icon, status_pill,
    table_row_shell,
};
use crate::nav::nav_icon;
use crate::router::RunAnalysisTab;
use crate::theme::WarMonTheme;

pub fn render_run_analysis_view(
    tab: RunAnalysisTab,
    runs: &RunsState,
    catalog: &CatalogState,
    theme: &WarMonTheme,
) -> AnyElement {
    match tab {
        RunAnalysisTab::Arbitrations => {
            let total_drones: i64 = runs
                .arbi_runs
                .iter()
                .map(|r| i64::from(r.drones_killed))
                .sum();
            let total_vitus: i64 = runs
                .arbi_runs
                .iter()
                .filter_map(|r| r.actual_vitus.map(i64::from))
                .sum();

            let kpis = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(kpi_card_with_icon(
                    game_icon(
                        catalog,
                        "nav_run_analysis",
                        IconName::Activity,
                        18.0,
                        theme.palette.primary,
                    ),
                    "HOST ARBI RUNS",
                    runs.arbi_runs.len().to_string(),
                    "Host-only accurate telemetry",
                    theme.palette.primary,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    nav_icon(catalog, NavEntry::RunAnalysis, 18.0, theme.palette.accent),
                    "DRONES KILLED",
                    total_drones.to_string(),
                    "Across recorded runs",
                    theme.palette.accent,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    game_icon(
                        catalog,
                        "vitus",
                        IconName::Flame,
                        18.0,
                        theme.semantic.currency_vitus,
                    ),
                    "VITUS COLLECTED",
                    total_vitus.to_string(),
                    "Mission-diff auto-verified",
                    theme.semantic.currency_vitus,
                    theme,
                ));

            let mut panel = section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::RunAnalysis, 16.0, theme.palette.primary),
                format!("Arbitration Runs ({} recorded)", runs.arbi_runs.len()),
                None,
            );
            if runs.arbi_runs.is_empty() {
                panel = panel.child(empty_state_with_icon(
                    nav_icon(catalog, NavEntry::RunAnalysis, 22.0, theme.palette.muted),
                    "No Arbitration Runs Logged",
                    "Host an Arbitration in Warframe or import an archived EE.log to analyze Vitus Luck and drone spawns.",
                    theme,
                ));
            } else {
                for (idx, run) in runs.arbi_runs.iter().take(20).enumerate() {
                    let spawns: Vec<SpawnCoord> = run
                        .spawn_coords_json
                        .as_deref()
                        .and_then(|s| serde_json::from_str(s).ok())
                        .unwrap_or_default();
                    let luck = run
                        .luck_percentile
                        .map_or_else(|| "—".to_owned(), |p| format!("P{p:.0}"));
                    panel = panel.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.palette.foreground.to_gpui_rgb())
                                            .child(format!(
                                                "{} ({})",
                                                run.node_id, run.mission_type
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(format!(
                                                "{} rot · {} drones · {} spawn points",
                                                run.rotations,
                                                run.drones_killed,
                                                spawns.len()
                                            )),
                                    ),
                            )
                            .child(status_pill(
                                format!(
                                    "Vitus {}",
                                    run.actual_vitus
                                        .map_or_else(|| "auto".to_owned(), |v| v.to_string())
                                ),
                                theme.semantic.currency_vitus,
                            ))
                            .child(status_pill(format!("Luck {luck}"), theme.palette.accent)),
                    );
                }
            }

            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(kpis)
                .child(panel)
                .into_any_element()
        }
        RunAnalysisTab::ProfitTaker => {
            let sob = compute_pt_sum_of_best(&runs.pt_runs);
            let kpis = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(kpi_card_with_icon(
                    game_icon(
                        catalog,
                        "world_profit_taker",
                        IconName::Zap,
                        18.0,
                        theme.palette.primary,
                    ),
                    "SUM OF BEST",
                    sob.map_or_else(
                        || "—".to_owned(),
                        |(ms, _)| format!("{:.2}s", (ms as f64) / 1_000.0),
                    ),
                    sob.map_or_else(
                        || "Complete a clean 4-phase run".to_owned(),
                        |(_, s)| {
                            format!(
                                "P1 {:.1}s · P2 {:.1}s · P3 {:.1}s · P4 {:.1}s",
                                s[0] as f64 / 1_000.0,
                                s[1] as f64 / 1_000.0,
                                s[2] as f64 / 1_000.0,
                                s[3] as f64 / 1_000.0
                            )
                        },
                    ),
                    theme.palette.primary,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    game_icon(
                        catalog,
                        "world_vallis",
                        IconName::Activity,
                        18.0,
                        theme.palette.accent,
                    ),
                    "RECORDED PT RUNS",
                    runs.pt_runs.len().to_string(),
                    "4-phase shield/armor splits",
                    theme.palette.accent,
                    theme,
                ));

            let mut list = section_panel_with_icon(
                theme,
                game_icon(
                    catalog,
                    "world_profit_taker",
                    IconName::Target,
                    16.0,
                    theme.palette.primary,
                ),
                format!("Profit-Taker Runs ({})", runs.pt_runs.len()),
                None,
            );
            if runs.pt_runs.is_empty() {
                list = list.child(empty_state_with_icon(
                    game_icon(
                        catalog,
                        "world_profit_taker",
                        IconName::Target,
                        22.0,
                        theme.palette.muted,
                    ),
                    "No Profit-Taker Runs Recorded",
                    "Run Profit-Taker in Orb Vallis or import an EE.log to view 4-phase splits and Sum of Best.",
                    theme,
                ));
            } else {
                for (idx, run) in runs.pt_runs.iter().take(20).enumerate() {
                    let splits: Vec<ProfitTakerPhaseSplit> =
                        serde_json::from_str(&run.phases_json).unwrap_or_default();
                    let mut badges = div().flex().flex_row().gap(px(6.0));
                    if run.bugged {
                        badges = badges.child(status_pill("Bugged", theme.palette.danger));
                    }
                    if run.host_migration {
                        badges = badges.child(status_pill("Host Migration", theme.palette.warning));
                    }
                    if run.flight_unreliable {
                        badges =
                            badges.child(status_pill("Flight Unreliable", theme.palette.warning));
                    }
                    list = list.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(format!(
                                        "{:.2}s Total · {} Phases · Flight {}",
                                        (run.total_ms as f64) / 1_000.0,
                                        splits.len(),
                                        run.flight_ms.map_or_else(
                                            || "—".to_owned(),
                                            |f| format!("{:.2}s", (f as f64) / 1_000.0)
                                        )
                                    )),
                            )
                            .child(badges),
                    );
                }
            }

            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(kpis)
                .child(list)
                .into_any_element()
        }
    }
}
