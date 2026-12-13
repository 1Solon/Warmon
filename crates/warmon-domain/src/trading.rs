//! Pure Trading, 3-Stage `Order Match`, FIFO `Cost Lot` P&L, Bulk Reprice, and Sync Quantities
//! engines (`09-views-progression.md`, `10-views-market-stats-wiki.md`).

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{
    BulkSellIntent, MarketVariant, MyMarketOrder, MyRivenContract, OrderIntentState,
    TradeDirection, TradeOrderMatch, TradeRecord, WfmOrderSummary,
};

// ============================================================================
// 1. 3-Stage Trade -> Order Match Engine
// ============================================================================

/// Resolve a completed `TradeRecord` against active WFM `MyMarketOrder`s and `MyRivenContract`s
/// across 3 deterministic stages:
/// - Stage 1 (`exact_order_price`): exact `(variant, order_type, platinum)` match
/// - Stage 2 (`variant_negotiated`): exact `(variant, order_type)` match (negotiated price)
/// - Stage 3 (`riven_contract`): active `MyRivenContract` name/weapon match
pub fn match_trade_to_orders(
    trade: &TradeRecord,
    my_orders: &[MyMarketOrder],
    my_rivens: &[MyRivenContract],
    matched_at_ms: i64,
) -> Option<TradeOrderMatch> {
    let expected_order_type = match trade.trade_type.as_str() {
        "sale" => "sell",
        "purchase" => "buy",
        _ => return None,
    };
    let expected_dir = if expected_order_type == "sell" {
        TradeDirection::Given
    } else {
        TradeDirection::Received
    };
    let trade_plat = if expected_order_type == "sell" {
        trade.plat_gained
    } else {
        trade.plat_spent
    };

    // Stage 1: exact variant + side + exact platinum match.
    for item in trade.items.iter().filter(|i| i.direction == expected_dir) {
        if let Some(ref slug) = item.market_slug {
            let var = MarketVariant {
                market_slug: slug.clone(),
                mod_rank: item.mod_rank,
                subtype: item.subtype.clone(),
            };
            if let Some(order) = my_orders.iter().find(|o| {
                o.order_type == expected_order_type
                    && o.variant == var
                    && o.platinum * item.quantity.max(1) == trade_plat
            }) {
                return Some(TradeOrderMatch {
                    trade_id: trade.id.clone(),
                    match_stage: "stage1_exact".to_owned(),
                    wfm_order_id: Some(order.order_id.clone()),
                    wfm_contract_id: None,
                    matched_slug: Some(slug.clone()),
                    closed_qty: Some(item.quantity.max(1)),
                    status: "pending_confirm".to_owned(),
                    matched_at_ms,
                });
            }
        }
    }

    // Stage 2: exact variant + side (negotiated price).
    for item in trade.items.iter().filter(|i| i.direction == expected_dir) {
        if let Some(ref slug) = item.market_slug {
            let var = MarketVariant {
                market_slug: slug.clone(),
                mod_rank: item.mod_rank,
                subtype: item.subtype.clone(),
            };
            if let Some(order) = my_orders
                .iter()
                .find(|o| o.order_type == expected_order_type && o.variant == var)
            {
                return Some(TradeOrderMatch {
                    trade_id: trade.id.clone(),
                    match_stage: "stage2_variant".to_owned(),
                    wfm_order_id: Some(order.order_id.clone()),
                    wfm_contract_id: None,
                    matched_slug: Some(slug.clone()),
                    closed_qty: Some(item.quantity.max(1)),
                    status: "pending_confirm".to_owned(),
                    matched_at_ms,
                });
            }
        }
    }

    // Stage 3: Riven contract match (for sales of veiled/unveiled Rivens).
    if expected_order_type == "sell" {
        for item in trade.items.iter().filter(|i| i.direction == expected_dir) {
            let lower = item.item_name.to_ascii_lowercase();
            if let Some(contract) = my_rivens.iter().find(|c| {
                !c.closed
                    && (lower.contains(&c.weapon_slug.to_ascii_lowercase())
                        || lower.contains(&c.riven_name.to_ascii_lowercase()))
            }) {
                return Some(TradeOrderMatch {
                    trade_id: trade.id.clone(),
                    match_stage: "stage3_riven_contract".to_owned(),
                    wfm_order_id: None,
                    wfm_contract_id: Some(contract.contract_id.clone()),
                    matched_slug: None,
                    closed_qty: Some(1),
                    status: "pending_confirm".to_owned(),
                    matched_at_ms,
                });
            }
        }
    }

    None
}

// ============================================================================
// 2. Pure FIFO Cost Lot Engine (Matched Flip P&L vs. Farmed/Unmatched Sales)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenCostLot {
    pub lot_key: String,
    pub remaining_qty: i64,
    pub unit_cost_plat: f64,
    pub acquired_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FifoPnlReport {
    pub total_net_plat_flow: i64,
    pub total_sold_qty: i64,
    pub matched_sold_qty: i64,
    pub unmatched_farmed_qty: i64,
    pub matched_revenue_plat: f64,
    pub matched_cost_basis_plat: f64,
    pub matched_profit_plat: f64,
    pub matched_roi_pct: Option<f64>,
    pub unmatched_farmed_revenue_plat: f64,
    pub open_lots: Vec<OpenCostLot>,
}

/// Build chronological FIFO Cost Lots from the earliest trade up to `range_end_ms`, then report
/// realized Matched Flip P&L separately from Farmed/Unmatched sales strictly within `[range_start_ms, range_end_ms]`.
pub fn compute_fifo_pnl(
    trades: &[TradeRecord],
    cached_medians: &BTreeMap<String, f64>,
    range_start_ms: i64,
    range_end_ms: i64,
) -> FifoPnlReport {
    let mut ordered: Vec<&TradeRecord> = trades
        .iter()
        .filter(|t| t.occurred_at_ms <= range_end_ms)
        .collect();
    ordered.sort_by_key(|t| (t.occurred_at_ms, t.id.as_str()));

    let mut lots: BTreeMap<String, VecDeque<OpenCostLot>> = BTreeMap::new();
    let mut report = FifoPnlReport::default();

    for trade in ordered {
        let in_range = trade.occurred_at_ms >= range_start_ms;
        if in_range {
            report.total_net_plat_flow += trade.plat_gained - trade.plat_spent;
        }

        // 1. Incoming items (`Received`) create FIFO Cost Lots (allocated from `plat_spent`).
        let recv_items: Vec<_> = trade
            .items
            .iter()
            .filter(|i| i.direction == TradeDirection::Received && i.quantity > 0)
            .collect();
        let recv_unit_costs =
            allocate_platinum(&recv_items, trade.plat_spent as f64, cached_medians);
        for (item, unit_cost) in recv_items.iter().zip(recv_unit_costs) {
            let key = lot_key_for_item(item);
            lots.entry(key.clone()).or_default().push_back(OpenCostLot {
                lot_key: key,
                remaining_qty: item.quantity,
                unit_cost_plat: unit_cost,
                acquired_at_ms: trade.occurred_at_ms,
            });
        }

        // 2. Outgoing items (`Given`) consume prior FIFO Cost Lots first; remainder is Farmed/Unmatched.
        let given_items: Vec<_> = trade
            .items
            .iter()
            .filter(|i| i.direction == TradeDirection::Given && i.quantity > 0)
            .collect();
        let given_unit_rev =
            allocate_platinum(&given_items, trade.plat_gained as f64, cached_medians);
        for (item, unit_rev) in given_items.iter().zip(given_unit_rev) {
            let key = lot_key_for_item(item);
            let mut qty_to_sell = item.quantity;
            let mut matched_qty = 0i64;
            let mut cost_basis = 0.0_f64;

            if let Some(queue) = lots.get_mut(&key) {
                while qty_to_sell > 0 {
                    let Some(front) = queue.front_mut() else {
                        break;
                    };
                    let take = qty_to_sell.min(front.remaining_qty);
                    cost_basis += (take as f64) * front.unit_cost_plat;
                    matched_qty += take;
                    front.remaining_qty -= take;
                    qty_to_sell -= take;
                    if front.remaining_qty == 0 {
                        queue.pop_front();
                    }
                }
            }

            let unmatched_qty = qty_to_sell;
            if in_range {
                report.total_sold_qty += item.quantity;
                report.matched_sold_qty += matched_qty;
                report.unmatched_farmed_qty += unmatched_qty;
                let matched_rev = (matched_qty as f64) * unit_rev;
                report.matched_revenue_plat += matched_rev;
                report.matched_cost_basis_plat += cost_basis;
                report.matched_profit_plat += matched_rev - cost_basis;
                report.unmatched_farmed_revenue_plat += (unmatched_qty as f64) * unit_rev;
            }
        }
    }

    if report.matched_cost_basis_plat > 0.0 {
        report.matched_roi_pct =
            Some((report.matched_profit_plat / report.matched_cost_basis_plat) * 100.0);
    }

    for q in lots.into_values() {
        for lot in q {
            if lot.remaining_qty > 0 {
                report.open_lots.push(lot);
            }
        }
    }

    report
}

fn lot_key_for_item(item: &crate::TradeItemLine) -> String {
    if let Some(ref slug) = item.market_slug {
        format!("{}:{}:{}", slug.as_str(), item.mod_rank, item.subtype)
    } else {
        format!("raw:{}", item.item_name.trim().to_ascii_lowercase())
    }
}

fn allocate_platinum(
    items: &[&crate::TradeItemLine],
    total_plat: f64,
    cached_medians: &BTreeMap<String, f64>,
) -> Vec<f64> {
    if items.is_empty() {
        return Vec::new();
    }
    if total_plat <= 0.0 {
        return vec![0.0; items.len()];
    }

    // Use median-weighted allocation ONLY when every item has a cached positive median price.
    let weights: Option<Vec<f64>> = items
        .iter()
        .map(|it| {
            let slug = it.market_slug.as_ref()?.as_str();
            let med = *cached_medians.get(slug)?;
            (med > 0.0).then_some(med * (it.quantity as f64))
        })
        .collect();

    if let Some(w) = weights {
        let sum_w: f64 = w.iter().sum();
        if sum_w > 0.0 {
            return items
                .iter()
                .zip(w)
                .map(|(it, wi)| (total_plat * (wi / sum_w)) / (it.quantity.max(1) as f64))
                .collect();
        }
    }

    // Equal per-unit fallback.
    let total_units: i64 = items.iter().map(|i| i.quantity.max(1)).sum();
    let per_unit = total_plat / (total_units.max(1) as f64);
    vec![per_unit; items.len()]
}

// ============================================================================
// 3. Bulk Reprice, Sync Quantities & Bulk Sell Reconciliation
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepriceStrategy {
    UndercutLowestBy(i64),
    MatchLowest,
    MatchSecondLowest,
    MatchWa48h,
    RelativeDelta(i64),
}

/// Compute self-excluding target platinum for an order respecting unit normalization (`platinum / per_trade`)
/// and mandatory floor/ceiling guardrails (`10-views-market-stats-wiki.md §1`).
pub fn compute_reprice_target(
    order: &MyMarketOrder,
    my_user_slug: &str,
    live_orders: &[WfmOrderSummary],
    wa_price_48h: Option<f64>,
    strategy: RepriceStrategy,
    min_sell_floor: i64,
    max_buy_ceiling: Option<i64>,
) -> Option<i64> {
    let my_lower = my_user_slug.to_ascii_lowercase();
    let mut competitor_units: Vec<i64> = live_orders
        .iter()
        .filter(|o| {
            o.seller_slug.to_ascii_lowercase() != my_lower
                && o.seller_status.eq_ignore_ascii_case("ingame")
        })
        .map(|o| {
            let pt = o.per_trade.unwrap_or(1).max(1);
            (o.platinum / pt).max(1)
        })
        .collect();
    competitor_units.sort_unstable();

    let raw_unit_target = match strategy {
        RepriceStrategy::UndercutLowestBy(n) => competitor_units.first().map(|&p| p - n),
        RepriceStrategy::MatchLowest => competitor_units.first().copied(),
        RepriceStrategy::MatchSecondLowest => competitor_units
            .get(1)
            .or_else(|| competitor_units.first())
            .copied(),
        RepriceStrategy::MatchWa48h => wa_price_48h.map(|v| v.round() as i64),
        RepriceStrategy::RelativeDelta(delta) => Some(order.platinum + delta),
    }?;

    let my_per_trade = order.per_trade.unwrap_or(1).max(1);
    let scaled = raw_unit_target.max(1) * my_per_trade;
    if order.order_type == "sell" {
        Some(scaled.max(min_sell_floor.max(1)))
    } else if let Some(ceil) = max_buy_ceiling {
        Some(scaled.clamp(1, ceil.max(1)))
    } else {
        Some(scaled.max(1))
    }
}

/// Reconcile leftover `in_flight` `BulkSellIntent`s on startup against live `GET /v2/orders/my`.
pub fn reconcile_in_flight_intents(
    intents: &mut [BulkSellIntent],
    live_my_orders: &[MyMarketOrder],
) -> usize {
    let mut reconciled = 0usize;
    for intent in intents.iter_mut() {
        if intent.state != OrderIntentState::InFlight {
            continue;
        }
        if let Some(found) = live_my_orders.iter().find(|o| {
            o.order_type == "sell"
                && o.variant == intent.variant
                && o.platinum == intent.target_platinum
        }) {
            intent.state = OrderIntentState::Reconciled;
            intent.wfm_order_id = Some(found.order_id.clone());
            reconciled += 1;
        } else {
            // Did not land on WFM before crash -> safe to re-queue as `pending`.
            intent.state = OrderIntentState::Pending;
        }
    }
    reconciled
}

/// Anti-double-count Daily Trades metric (`10-views-market-stats-wiki.md §3`).
pub fn effective_daily_trades(trades_table_count: i64, snapshot_trades_count: Option<i64>) -> i64 {
    trades_table_count.max(snapshot_trades_count.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarketSlug, TradeItemLine};
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn fifo_conserves_sold_quantity_and_matched_profit(
            buy_qty in 1i64..20,
            buy_plat in 10i64..500,
            sell_qty in 1i64..30,
            sell_plat in 10i64..800,
        ) {
            let slug = MarketSlug::new("ash_prime_set").expect("slug");
            let trades = vec![
                TradeRecord {
                    id: "b1".into(),
                    occurred_at_ms: 1_000,
                    trade_type: "purchase".into(),
                    partner_name: None,
                    plat_gained: 0,
                    plat_spent: buy_plat,
                    credits_tax: None,
                    source: "live".into(),
                    source_record_id: None,
                    import_batch_id: None,
                    log_stamp: None,
                    notes: None,
                    edited_at_ms: None,
                    items: vec![TradeItemLine {
                        direction: TradeDirection::Received,
                        internal_path: None,
                        market_slug: Some(slug.clone()),
                        item_name: "Ash Prime Set".into(),
                        quantity: buy_qty,
                        mod_rank: -1,
                        subtype: String::new(),
                    }],
                },
                TradeRecord {
                    id: "s1".into(),
                    occurred_at_ms: 2_000,
                    trade_type: "sale".into(),
                    partner_name: None,
                    plat_gained: sell_plat,
                    plat_spent: 0,
                    credits_tax: None,
                    source: "live".into(),
                    source_record_id: None,
                    import_batch_id: None,
                    log_stamp: None,
                    notes: None,
                    edited_at_ms: None,
                    items: vec![TradeItemLine {
                        direction: TradeDirection::Given,
                        internal_path: None,
                        market_slug: Some(slug),
                        item_name: "Ash Prime Set".into(),
                        quantity: sell_qty,
                        mod_rank: -1,
                        subtype: String::new(),
                    }],
                },
            ];

            let report = compute_fifo_pnl(&trades, &BTreeMap::new(), 0, 5_000);
            prop_assert_eq!(report.total_sold_qty, report.matched_sold_qty + report.unmatched_farmed_qty);
            prop_assert_eq!(report.total_sold_qty, sell_qty);
            prop_assert_eq!(report.matched_sold_qty, buy_qty.min(sell_qty));
            prop_assert_eq!(report.total_net_plat_flow, sell_plat - buy_plat);
            let diff = (report.matched_profit_plat - (report.matched_revenue_plat - report.matched_cost_basis_plat)).abs();
            prop_assert!(diff < 1e-6);
        }
    }

    #[test]
    fn reprice_excludes_self_and_enforces_min_floor() {
        let slug = MarketSlug::new("ash_prime_set").expect("slug");
        let my_order = MyMarketOrder {
            order_id: "ord1".into(),
            item_id: "i1".into(),
            variant: MarketVariant::new(slug, None, None),
            order_type: "sell".into(),
            platinum: 100,
            quantity: 1,
            per_trade: None,
            amber_stars: None,
            cyan_stars: None,
            visible: true,
            synced_at_ms: 0,
        };
        let book = vec![
            WfmOrderSummary {
                order_id: "ord1".into(),
                seller_slug: "my_ign".into(),
                seller_status: "ingame".into(),
                platinum: 50,
                quantity: 1,
                per_trade: None,
                mod_rank: None,
                subtype: None,
            },
            WfmOrderSummary {
                order_id: "ord2".into(),
                seller_slug: "competitor".into(),
                seller_status: "ingame".into(),
                platinum: 95,
                quantity: 1,
                per_trade: None,
                mod_rank: None,
                subtype: None,
            },
        ];
        // Self-order at 50p MUST be excluded; competitor at 95p undercut by 2 -> 93p.
        let target = compute_reprice_target(
            &my_order,
            "my_ign",
            &book,
            None,
            RepriceStrategy::UndercutLowestBy(2),
            80,
            None,
        );
        assert_eq!(target, Some(93));

        // Troll listing below floor clamped up to floor 80p.
        let floored = compute_reprice_target(
            &my_order,
            "my_ign",
            &[WfmOrderSummary {
                order_id: "troll".into(),
                seller_slug: "troll".into(),
                seller_status: "ingame".into(),
                platinum: 5,
                quantity: 1,
                per_trade: None,
                mod_rank: None,
                subtype: None,
            }],
            None,
            RepriceStrategy::UndercutLowestBy(1),
            80,
            None,
        );
        assert_eq!(floored, Some(80));
    }
}
