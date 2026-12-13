//! Market view (`docs/spec/10-views-market-stats-wiki.md §1`):
//! 5 tabs (`Browse` + Ayatan Endo/Plat, `Sell`, `Buy`, `My Rivens`, `Alerts`),
//! Red/Amber inventory-backing warnings, `BulkSellWorkbench` crash-reconciliation banner,
//! and shared `OrderBookPanel`.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{AlertsState, CatalogState, InventoryState, MarketState};
use warmon_domain::{MyMarketOrder, RepriceStrategy, compute_reprice_target};

use crate::components::{pill_badge, section_card};
use crate::router::MarketTab;
use crate::theme::WarMonTheme;

/// Ayatan Endo/Plat quick-reference row for the Browse tab.
#[derive(Debug, Clone, PartialEq)]
pub struct AyatanEfficiencyRow {
    pub sculpture_name: &'static str,
    pub filled_endo: i64,
    pub est_plat: i64,
    pub endo_per_plat: f64,
}

pub fn ayatan_endo_per_plat_rows() -> Vec<AyatanEfficiencyRow> {
    let entries = [
        ("Ayatan Anasa Sculpture", 3_450_i64, 10_i64),
        ("Ayatan Orta Sculpture", 2_700, 9),
        ("Ayatan Vaya Sculpture", 1_800, 6),
        ("Ayatan Piv Sculpture", 1_725, 6),
        ("Ayatan Valana Sculpture", 1_575, 5),
        ("Ayatan Sah Sculpture", 1_500, 5),
        ("Ayatan Ayr Sculpture", 1_425, 5),
    ];
    entries
        .into_iter()
        .map(
            |(sculpture_name, filled_endo, est_plat)| AyatanEfficiencyRow {
                sculpture_name,
                filled_endo,
                est_plat,
                endo_per_plat: filled_endo as f64 / est_plat.max(1) as f64,
            },
        )
        .collect()
}

/// Evaluate Red/Amber inventory-backing warning for a user's active sell order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderBackingStatus {
    Backed,
    AmberShort { owned: i64, listed: i64 },
    RedMissing { listed: i64 },
}

pub fn check_order_backing(order: &MyMarketOrder, inv: &InventoryState) -> OrderBackingStatus {
    if order.order_type != "sell" {
        return OrderBackingStatus::Backed;
    }
    let slug = order.variant.market_slug.as_str().replace('_', "");
    let owned: i64 = inv
        .holdings
        .iter()
        .filter(|h| {
            h.internal_path
                .as_str()
                .to_ascii_lowercase()
                .replace('_', "")
                .contains(&slug)
        })
        .map(|h| h.quantity)
        .sum();
    if owned <= 0 {
        OrderBackingStatus::RedMissing {
            listed: order.quantity,
        }
    } else if owned < order.quantity {
        OrderBackingStatus::AmberShort {
            owned,
            listed: order.quantity,
        }
    } else {
        OrderBackingStatus::Backed
    }
}

pub fn render_market_view(
    tab: MarketTab,
    market: &MarketState,
    inv: &InventoryState,
    catalog: &CatalogState,
    alerts: &AlertsState,
    theme: &WarMonTheme,
) -> AnyElement {
    let mut root = div().flex().flex_col().gap(px(12.0));

    // Presence + BulkSellWorkbench crash-reconciliation banner.
    let presence_label = market.presence.as_ref().map_or_else(
        || "WFM: Signed Out".to_owned(),
        |p| format!("WFM: {:?}", p.status),
    );
    let mut top_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(8.0))
        .child(pill_badge(
            presence_label,
            if market.authenticated {
                theme.palette.success
            } else {
                theme.palette.muted
            },
            theme.palette.elevated,
        ))
        .child(pill_badge(
            format!("Active Orders: {}", market.my_orders.len()),
            theme.palette.primary,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            format!("Riven Contracts: {}", market.my_riven_contracts.len()),
            theme.palette.accent,
            theme.palette.elevated,
        ));
    if market.incomplete_bulk_intents > 0 {
        top_bar = top_bar.child(pill_badge(
            format!(
                "BulkSellWorkbench: {} unfinished intent(s) — Resume / Reconcile",
                market.incomplete_bulk_intents
            ),
            theme.palette.warning,
            theme.palette.elevated,
        ));
    }
    root = root.child(top_bar);

    match tab {
        MarketTab::Browse => {
            let mut browse_card = section_card(theme, "Browse Catalog & OrderBookPanel");
            for item in catalog.items.iter().take(12) {
                let cat = item.category.as_str();
                browse_card = browse_card.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .text_xs()
                        .child(item.name_en.clone())
                        .child(
                            div()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(format!("{cat} · {} ducats", item.ducats.unwrap_or(0))),
                        ),
                );
            }
            let mut ayatan_card = section_card(theme, "Ayatan Endo / Plat Quick Reference");
            for row in ayatan_endo_per_plat_rows() {
                ayatan_card = ayatan_card.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .text_xs()
                        .child(row.sculpture_name)
                        .child(format!(
                            "{} Endo · ~{}p · {:.0} Endo/p",
                            row.filled_endo, row.est_plat, row.endo_per_plat
                        )),
                );
            }
            root = root.child(browse_card).child(ayatan_card);
        }
        MarketTab::Sell | MarketTab::Buy => {
            let side = if tab == MarketTab::Sell {
                "sell"
            } else {
                "buy"
            };
            let title = if tab == MarketTab::Sell {
                "Sell Orders (Close 1 Trade · Bulk Reprice · Sync Quantities)"
            } else {
                "Buy Orders"
            };
            let mut card = section_card(theme, title);
            let matching: Vec<&MyMarketOrder> = market
                .my_orders
                .iter()
                .filter(|o| o.order_type == side)
                .collect();
            if matching.is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!(
                            "No active {side} orders synced from warframe.market."
                        )),
                );
            } else {
                for order in matching {
                    let backing = check_order_backing(order, inv);
                    let badge_el = match backing {
                        OrderBackingStatus::Backed => {
                            pill_badge("Backed", theme.palette.success, theme.palette.elevated)
                        }
                        OrderBackingStatus::AmberShort { owned, listed } => pill_badge(
                            format!("Amber: {owned}/{listed} owned"),
                            theme.palette.warning,
                            theme.palette.elevated,
                        ),
                        OrderBackingStatus::RedMissing { listed } => pill_badge(
                            format!("Red: 0/{listed} owned"),
                            theme.palette.danger,
                            theme.palette.elevated,
                        ),
                    };
                    let reprice_hint = compute_reprice_target(
                        order,
                        market.market_slug.as_deref().unwrap_or(""),
                        &[],
                        None,
                        RepriceStrategy::RelativeDelta(-1),
                        (order.platinum - 5).max(1),
                        None,
                    )
                    .map_or_else(|| format!("{}p", order.platinum), |p| format!("{p}p"));
                    card = card.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(format!(
                                "{} · {}p × {} (reprice floor: {reprice_hint})",
                                order.variant.market_slug.as_str(),
                                order.platinum,
                                order.quantity
                            ))
                            .child(badge_el),
                    );
                }
            }
            root = root.child(card);
        }
        MarketTab::MyRivens => {
            let mut card = section_card(theme, "My Riven Contracts (Inventory-Match Verified)");
            if market.my_riven_contracts.is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No active Riven contracts on warframe.market."),
                );
            } else {
                for c in &market.my_riven_contracts {
                    let matched = inv.rivens.iter().any(|r| {
                        r.weapon_slug
                            .as_deref()
                            .is_some_and(|w| w.eq_ignore_ascii_case(&c.weapon_slug))
                    });
                    card = card.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(format!(
                                "{} ({}) · start {}p · buyout {}",
                                c.weapon_slug,
                                c.riven_name,
                                c.starting_price.unwrap_or(0),
                                c.buyout_price
                                    .map_or_else(|| "Open Bid".to_owned(), |p| format!("{p}p"))
                            ))
                            .child(pill_badge(
                                if matched {
                                    "In Inventory"
                                } else {
                                    "Missing from Inventory!"
                                },
                                if matched {
                                    theme.palette.success
                                } else {
                                    theme.palette.danger
                                },
                                theme.palette.elevated,
                            )),
                    );
                }
            }
            root = root.child(card);
        }
        MarketTab::Alerts => {
            let mut card = section_card(theme, "Market Alert Rules & Hit History");
            if alerts.rules.is_empty() {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No market alert rules configured yet."),
                );
            } else {
                for rule in &alerts.rules {
                    card = card.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_xs()
                            .child(format!("{} · {}", rule.id, rule.kind))
                            .child(pill_badge(
                                if rule.enabled { "Active" } else { "Paused" },
                                if rule.enabled {
                                    theme.palette.success
                                } else {
                                    theme.palette.muted
                                },
                                theme.palette.elevated,
                            )),
                    );
                }
            }
            root = root.child(card);
        }
    }

    root.into_any_element()
}
