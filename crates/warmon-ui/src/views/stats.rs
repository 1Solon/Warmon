//! Stats view (`docs/spec/10-views-market-stats-wiki.md §3`):
//! - `Tracking`: daily wealth summary, gap-honest dual-series history (no synthetic interpolation),
//!   and anti-double-count Daily Trades counter (`effective_daily_trades`).
//! - `Personal`: career stats, Mastery summary, and Loadout Showcase.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{InventoryState, MarketState, RunsState};
use warmon_domain::effective_daily_trades;

use crate::components::{pill_badge, section_card};
use crate::router::StatsTab;
use crate::theme::WarMonTheme;

pub fn render_stats_view(
    tab: StatsTab,
    inv: &InventoryState,
    market: &MarketState,
    runs: &RunsState,
    theme: &WarMonTheme,
) -> AnyElement {
    let mut root = div().flex().flex_col().gap(px(12.0));

    match tab {
        StatsTab::Tracking => {
            let latest = market.daily_wealth.last();
            let eff_trades = effective_daily_trades(
                market.trades.len() as i64,
                latest.and_then(|d| d.trades_count),
            );
            let summary = section_card(theme, "Daily Wealth Summary & Anti-Double-Count Trades")
                .child(div().text_xs().child(format!(
                    "Platinum: {}p · Credits: {} · Endo: {} · Ducats: {} · Aya: {} · Vitus: {}",
                    inv.currencies.platinum,
                    inv.currencies.regular_credits,
                    inv.currencies.endo,
                    inv.currencies.ducats,
                    inv.currencies.aya,
                    inv.currencies.vitus_essence
                )))
                .child(div().flex().flex_row().gap(px(8.0)).child(pill_badge(
                    format!("Daily Trades Used: {eff_trades} (max(logged, snapshot))"),
                    theme.palette.accent,
                    theme.palette.elevated,
                )));
            root = root.child(summary);

            let mut history = section_card(
                theme,
                "Gap-Honest Dual-Series Wealth History (Missing Days Stay Gapped)",
            );
            if market.daily_wealth.is_empty() {
                history = history.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No daily wealth snapshots recorded yet."),
                );
            } else {
                for snap in market.daily_wealth.iter().rev().take(14) {
                    history = history.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_xs()
                            .child(snap.day_local.clone())
                            .child(format!(
                                "Plat {}p · InvVal {}p · Relics {} · Trades {}",
                                snap.platinum.unwrap_or(0),
                                snap.inventory_value_plat.unwrap_or(0),
                                snap.relics_opened.unwrap_or(0),
                                effective_daily_trades(0, snap.trades_count)
                            )),
                    );
                }
            }
            root = root.child(history);
        }
        StatsTab::Personal => {
            let total_xp: i64 = inv.mastery_xp.iter().map(|m| m.xp).sum();
            let mr = ((total_xp as f64) / 2_500.0).sqrt().floor() as i32;
            let equipped: Vec<&str> = inv
                .holdings
                .iter()
                .filter(|h| h.equipped)
                .map(|h| h.internal_path.as_str())
                .collect();

            let career = section_card(theme, "Personal Career & Mastery Summary")
                .child(div().text_xs().child(format!(
                    "Mastery Rank: MR {mr} ({total_xp} XP across {} tracked items)",
                    inv.mastery_xp.len()
                )))
                .child(div().text_xs().child(format!(
                    "Recorded Runs: {} Missions · {} Arbitrations · {} Profit-Taker · {} Trades",
                    runs.mission_runs.len(),
                    runs.arbi_runs.len(),
                    runs.pt_runs.len(),
                    market.trades.len()
                )));
            root = root.child(career);

            let mut loadout = section_card(theme, "Loadout Showcase");
            if equipped.is_empty() {
                loadout = loadout.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No equipped loadout items detected in current inventory snapshot."),
                );
            } else {
                for path in equipped.iter().take(10) {
                    loadout = loadout.child(div().text_xs().child((*path).to_owned()));
                }
            }
            root = root.child(loadout);
        }
    }

    root.into_any_element()
}
