//! Stats view (`docs/spec/10-views-market-stats-wiki.md §3`):
//! - `Tracking`: Wealth KPI cards, bar-chart wealth timeline, and anti-double-count Daily Trades.
//! - `Personal`: Career metrics, Mastery summary, and Loadout Showcase with real catalog names & icons.

use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState, MarketState, RunsState};
use warmon_domain::{NavEntry, effective_daily_trades};

use crate::components::{
    compute_mastery_summary, empty_state_with_icon, format_compact, format_int, game_icon,
    item_artwork, kpi_card_with_icon, progress_bar, section_panel_with_icon, status_pill,
    table_row_shell,
};
use crate::nav::nav_icon;
use crate::router::StatsTab;
use crate::theme::WarMonTheme;

pub fn render_stats_view(
    tab: StatsTab,
    inv: &InventoryState,
    catalog: &CatalogState,
    market: &MarketState,
    runs: &RunsState,
    theme: &WarMonTheme,
) -> (AnyElement, Vec<String>) {
    let mut missing_icons = Vec::new();
    let mut root = div().flex().flex_col().gap(px(14.0));

    match tab {
        StatsTab::Tracking => {
            let latest = market.daily_wealth.last();
            let eff_trades = effective_daily_trades(
                market.trades.len() as i64,
                latest.and_then(|d| d.trades_count),
            );

            let kpis = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(kpi_card_with_icon(
                    game_icon(
                        catalog,
                        "platinum",
                        IconName::Coins,
                        18.0,
                        theme.semantic.currency_plat,
                    ),
                    "PLATINUM",
                    format!("{}p", format_int(inv.currencies.platinum)),
                    format!(
                        "{} Ducats · {} Aya",
                        format_int(inv.currencies.ducats),
                        inv.currencies.aya
                    ),
                    theme.semantic.currency_plat,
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
                    "CREDITS",
                    format_compact(inv.currencies.regular_credits),
                    format!("{} Endo", format_compact(inv.currencies.endo)),
                    theme.semantic.currency_credits,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    nav_icon(
                        catalog,
                        NavEntry::MarketAnalysis,
                        18.0,
                        theme.palette.accent,
                    ),
                    "DAILY TRADES USED",
                    eff_trades.to_string(),
                    "Anti-double-count max(logged, snapshot)",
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
                    "VITUS ESSENCE",
                    format_int(inv.currencies.vitus_essence),
                    format!("{} daily snapshots", market.daily_wealth.len()),
                    theme.semantic.currency_vitus,
                    theme,
                ));
            root = root.child(kpis);

            let mut history = section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::Stats, 16.0, theme.palette.primary),
                "Gap-Honest Dual-Series Wealth History",
                Some(status_pill("Missing days stay gapped", theme.palette.muted)),
            );
            if market.daily_wealth.is_empty() {
                history = history.child(empty_state_with_icon(
                    nav_icon(catalog, NavEntry::Stats, 22.0, theme.palette.muted),
                    "No Daily Wealth Snapshots Yet",
                    "Daily snapshots accrue automatically as you sync inventory or import AlecaFrame history.",
                    theme,
                ));
            } else {
                let max_plat = market
                    .daily_wealth
                    .iter()
                    .map(|d| {
                        d.platinum
                            .unwrap_or(0)
                            .max(d.inventory_value_plat.unwrap_or(0))
                    })
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;
                for (idx, snap) in market.daily_wealth.iter().rev().take(21).enumerate() {
                    let plat = snap.platinum.unwrap_or(0);
                    let inv_val = snap.inventory_value_plat.unwrap_or(0);
                    history = history.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .w(px(96.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(snap.day_local.clone()),
                            )
                            .child(div().flex_1().child(progress_bar(
                                plat as f32 / max_plat,
                                theme.semantic.currency_plat,
                                theme.palette.elevated,
                                6.0,
                            )))
                            .child(
                                div()
                                    .w(px(90.0))
                                    .text_right()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.semantic.currency_plat.to_gpui_rgb())
                                    .child(format!("{}p", format_int(plat))),
                            )
                            .child(
                                div()
                                    .w(px(110.0))
                                    .text_right()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(format!("Inv {}p", format_int(inv_val))),
                            )
                            .child(status_pill(
                                format!(
                                    "{} Relics · {} Trades",
                                    snap.relics_opened.unwrap_or(0),
                                    effective_daily_trades(0, snap.trades_count)
                                ),
                                theme.palette.accent,
                            )),
                    );
                }
            }
            root = root.child(history);
        }
        StatsTab::Personal => {
            let mastery = compute_mastery_summary(inv, catalog);
            let equipped: Vec<_> = inv.holdings.iter().filter(|h| h.equipped).collect();

            let kpis = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(kpi_card_with_icon(
                    nav_icon(catalog, NavEntry::Mastery, 18.0, theme.palette.primary),
                    "MASTERY RANK",
                    mastery.label,
                    format!(
                        "{} MR XP across {} items",
                        format_compact(mastery.total_mr_xp),
                        inv.mastery_xp.len()
                    ),
                    theme.palette.primary,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    nav_icon(catalog, NavEntry::Missions, 18.0, theme.palette.accent),
                    "MISSIONS RECORDED",
                    runs.mission_runs.len().to_string(),
                    "Non-hub completed runs",
                    theme.palette.accent,
                    theme,
                ))
                .child(kpi_card_with_icon(
                    nav_icon(catalog, NavEntry::Market, 18.0, theme.palette.success),
                    "TRADES LOGGED",
                    market.trades.len().to_string(),
                    format!("{} holdings owned", inv.holdings.len()),
                    theme.palette.success,
                    theme,
                ));
            root = root.child(kpis);

            let mut loadout = section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::Inventory, 16.0, theme.palette.primary),
                format!("Active Loadout Showcase ({} equipped)", equipped.len()),
                None,
            );
            if equipped.is_empty() {
                loadout = loadout.child(empty_state_with_icon(
                    nav_icon(catalog, NavEntry::Inventory, 22.0, theme.palette.muted),
                    "No Equipped Loadout Items Detected",
                    "Sync your live inventory while logged into Warframe to populate your active loadout.",
                    theme,
                ));
            } else {
                let mut loadout_grid = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(10.0))
                    .p(px(12.0));
                for h in equipped.iter().take(16) {
                    let path_str = h.internal_path.as_str();
                    let name = catalog.display_name_for(path_str);
                    loadout_grid = loadout_grid.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .w(px(236.0))
                            .p(px(10.0))
                            .rounded(theme.radius_sm())
                            .bg(theme.bg_deep().to_gpui_rgb())
                            .border_1()
                            .border_color(theme.hairline_border())
                            .hover(|s| {
                                s.bg(theme.palette.elevated.to_gpui_rgb())
                                    .border_color(theme.strong_border())
                            })
                            .child(item_artwork(
                                catalog,
                                path_str,
                                &h.category,
                                46.0,
                                theme,
                                &mut missing_icons,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.palette.foreground.to_gpui_rgb())
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(4.0))
                                            .child(status_pill(
                                                h.category.clone(),
                                                theme.palette.accent,
                                            ))
                                            .child(
                                                if let Some(f) = h.forma_count.filter(|f| *f > 0) {
                                                    status_pill(
                                                        format!("{f}F"),
                                                        theme.palette.primary,
                                                    )
                                                } else {
                                                    div().into_any_element()
                                                },
                                            ),
                                    ),
                            ),
                    );
                }
                loadout = loadout.child(loadout_grid);
            }
            root = root.child(loadout);
        }
    }

    (root.into_any_element(), missing_icons)
}
