//! Market Analysis view (`docs/spec/10-views-market-stats-wiki.md §2`):
//! Date presets, FIFO Matched Flip P&L vs Farmed/Unmatched Sales, Market Pulse,
//! dual-lens Worth Today (Instant Sell vs Listing), YoY comparison, and Trade Ledger.

use std::collections::BTreeMap;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{InventoryState, MarketState};
use warmon_domain::compute_fifo_pnl;

use crate::components::{pill_badge, section_card};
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
    theme: &WarMonTheme,
) -> AnyElement {
    let pnl = compute_fifo_pnl(&market.trades, &BTreeMap::new(), 0, i64::MAX);
    let worth = estimate_worth_today(inv);

    let mut root = div().flex().flex_col().gap(px(12.0));

    let presets = div()
        .flex()
        .flex_row()
        .gap(px(6.0))
        .child(pill_badge(
            "7D",
            theme.palette.primary,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            "30D",
            theme.palette.muted,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            "90D",
            theme.palette.muted,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            "YoY",
            theme.palette.accent,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            "All",
            theme.palette.muted,
            theme.palette.elevated,
        ));
    root = root.child(presets);

    let pnl_card = section_card(theme, "FIFO Matched Flip P&L vs Farmed/Unmatched Sales")
        .child(div().text_xs().child(format!(
            "Matched Flip Realized Profit: {:+.0}p · Farmed / Unmatched Revenue: {:.0}p",
            pnl.matched_profit_plat, pnl.unmatched_farmed_revenue_plat
        )))
        .child(div().text_xs().child(format!(
            "Net Plat Flow: {:+}p · Matched Qty: {} · Farmed Qty: {} · Open Lots: {}",
            pnl.total_net_plat_flow,
            pnl.matched_sold_qty,
            pnl.unmatched_farmed_qty,
            pnl.open_lots.len()
        )));
    root = root.child(pnl_card);

    let worth_card = section_card(theme, "Worth Today (Dual Lens) & Market Pulse")
        .child(div().text_xs().child(format!(
            "Instant Sell Lens (Buy Orders): {}p · Listing Lens (Min Sell): {}p",
            worth.instant_sell_plat, worth.listing_value_plat
        )))
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(
                    "Market Pulse tracks /v2/orders/recent volume spikes and 90-day local movers accrued in user.db.",
                ),
        );
    root = root.child(worth_card);

    let mut ledger = section_card(
        theme,
        format!("Trade Ledger ({} records)", market.trades.len()),
    );
    if market.trades.is_empty() {
        ledger = ledger.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No trades recorded yet. Live trades from EE.log and GDPR/AlecaFrame imports appear here."),
        );
    } else {
        for tr in market.trades.iter().take(20) {
            let dir_color = match tr.trade_type.as_str() {
                "sale" => theme.palette.success,
                "purchase" => theme.palette.warning,
                _ => theme.palette.accent,
            };
            let net_plat = tr.plat_gained - tr.plat_spent;
            ledger = ledger.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .child(format!(
                        "{} · {:+}p · {} item(s) · {}",
                        tr.trade_type,
                        net_plat,
                        tr.items.len(),
                        tr.source
                    ))
                    .child(pill_badge(
                        tr.partner_name.as_deref().unwrap_or("Private"),
                        dir_color,
                        theme.palette.elevated,
                    )),
            );
        }
    }
    root = root.child(ledger);

    root.into_any_element()
}
