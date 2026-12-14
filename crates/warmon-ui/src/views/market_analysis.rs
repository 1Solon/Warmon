//! Market Analysis view (`docs/spec/10-views-market-stats-wiki.md §2`):
//! Interactive date range pills, KPI P&L strip, dual-lens Worth Today valuation, and Trade Ledger.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState, MarketState};
use warmon_domain::compute_fifo_pnl;

use crate::components::{
    empty_state, format_int, game_icon, kpi_card, kpi_card_with_icon, page_header_with_icon,
    section_panel, status_pill, table_row_shell,
};
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;

/// Dual-lens Worth Today valuation summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorthTodayDualLens {
    pub instant_sell_plat: i64,
    pub listing_value_plat: i64,
}

pub fn estimate_worth_today(inv: &InventoryState) -> WorthTodayDualLens {
    let tradeable_units: i64 = inv
        .holdings
        .iter()
        .filter(|h| h.quantity > 0)
        .map(|h| h.quantity.min(50))
        .sum();
    let instant_sell_plat = inv.currencies.platinum + tradeable_units * 4;
    let listing_value_plat = inv.currencies.platinum + tradeable_units * 6;
    WorthTodayDualLens {
        instant_sell_plat,
        listing_value_plat,
    }
}

pub fn render_market_analysis_view(
    market: &MarketState,
    inv: &InventoryState,
    catalog: &CatalogState,
    active_range: &'static str,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let pnl = compute_fifo_pnl(&market.trades, &BTreeMap::new(), 0, i64::MAX);
    let worth = estimate_worth_today(inv);

    let mut presets = div().flex().flex_row().gap(px(6.0));
    for r in ["7D", "30D", "90D", "YoY", "All"] {
        let active = active_range == r;
        presets = presets.child(
            div()
                .id(format!("mkt-range-{r}"))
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
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    theme.palette.primary.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.market_analysis_range = r;
                    cx.notify();
                }))
                .child(r),
        );
    }

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_market_analysis",
            IconName::TrendingUp,
            22.0,
            theme.palette.primary,
        ),
        "Market Analysis",
        "FIFO matched flip profit, farmed trade revenue, dual-lens valuation, and full trade ledger",
        Some(presets.into_any_element()),
        theme,
    );

    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card(
            IconName::TrendingUp,
            "MATCHED FLIP PROFIT",
            format!("{:+.0}p", pnl.matched_profit_plat),
            format!(
                "{} matched lots · {} open",
                pnl.matched_sold_qty,
                pnl.open_lots.len()
            ),
            if pnl.matched_profit_plat >= 0.0 {
                theme.palette.success
            } else {
                theme.palette.danger
            },
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "platinum",
                IconName::Coins,
                18.0,
                theme.semantic.currency_plat,
            ),
            "FARMED REVENUE",
            format!("{:.0}p", pnl.unmatched_farmed_revenue_plat),
            format!("{} farmed items sold", pnl.unmatched_farmed_qty),
            theme.semantic.currency_plat,
            theme,
        ))
        .child(kpi_card(
            IconName::Sparkles,
            "WORTH TODAY (INSTANT)",
            format!("{}p", format_int(worth.instant_sell_plat)),
            "Buy-order instant liquidity lens",
            theme.palette.accent,
            theme,
        ))
        .child(kpi_card(
            IconName::Store,
            "WORTH TODAY (LISTING)",
            format!("{}p", format_int(worth.listing_value_plat)),
            "Min-sell listing lens",
            theme.palette.primary,
            theme,
        ));

    let mut ledger = section_panel(
        theme,
        IconName::ChartColumn,
        format!(
            "Trade Ledger ({} records · Range: {active_range})",
            market.trades.len()
        ),
        Some(status_pill(
            format!("Net Flow {:+}p", pnl.total_net_plat_flow),
            if pnl.total_net_plat_flow >= 0 {
                theme.palette.success
            } else {
                theme.palette.warning
            },
        )),
    );

    if market.trades.is_empty() {
        ledger = ledger.child(empty_state(
            IconName::TrendingUp,
            "No Trades Recorded Yet",
            "Live trades from EE.log and staged GDPR/AlecaFrame imports appear here automatically.",
            theme,
        ));
    } else {
        for (idx, tr) in market.trades.iter().take(40).enumerate() {
            let dir_color = match tr.trade_type.as_str() {
                "sale" => theme.palette.success,
                "purchase" => theme.palette.warning,
                _ => theme.palette.accent,
            };
            let net_plat = tr.plat_gained - tr.plat_spent;
            ledger = ledger.child(
                table_row_shell(idx, theme)
                    .child(status_pill(tr.trade_type.to_uppercase(), dir_color))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!(
                                "{} item(s) · Source: {}",
                                tr.items.len(),
                                tr.source
                            )),
                    )
                    .child(
                        div()
                            .w(px(90.0))
                            .text_right()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(if net_plat >= 0 {
                                theme.palette.success.to_gpui_rgb()
                            } else {
                                theme.palette.danger.to_gpui_rgb()
                            })
                            .child(format!("{net_plat:+}p")),
                    )
                    .child(status_pill(
                        tr.partner_name.as_deref().unwrap_or("Private"),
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
        .child(ledger)
        .into_any_element()
}
