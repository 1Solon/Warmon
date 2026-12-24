//! WFHelper-style Market view (`docs/spec/10-views-market-stats-wiki.md §1`):
//! 5 tabs (`Browse` + searchable Tradable Catalog card grid & Ayatan Endo/Plat with official icons,
//! `Sell`, `Buy`, `My Rivens`, `Alerts`), Red/Amber inventory-backing warnings, and click-to-inspect.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, UniformListScrollHandle, div, img, px,
    uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{AlertsState, CatalogState, InventoryState, MarketState};
use warmon_domain::{MyMarketOrder, NavEntry, RepriceStrategy, WfmStatus, compute_reprice_target};

use crate::components::{
    InspectorTarget, artwork_bay, category_accent, currency_readout, empty_state,
    empty_state_panel, empty_state_with_icon, game_icon, kpi_card, kpi_card_with_icon,
    resolve_item_icon, responsive_grid_columns, section_panel, section_panel_with_icon,
    status_pill, subtle_tag, table_row_shell, virtual_scroll_viewport,
};
use crate::image_cache::WarMonImageCache;
use crate::nav::nav_icon;
use crate::router::MarketTab;
use crate::shell::ShellRoot;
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

#[allow(clippy::too_many_arguments)]
pub fn render_market_view(
    tab: MarketTab,
    market: &MarketState,
    inv: &InventoryState,
    catalog: &Arc<CatalogState>,
    alerts: &AlertsState,
    search_query: &str,
    browse_scroll: &UniformListScrollHandle,
    content_width_px: f32,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let presence_label = market
        .presence
        .as_ref()
        .map_or("Signed Out", |p| match p.status {
            WfmStatus::Ingame => "In Game",
            WfmStatus::Online => "Online",
            WfmStatus::Invisible => "Invisible",
        });
    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card(
            IconName::Wifi,
            "WFM PRESENCE",
            presence_label,
            market
                .market_slug
                .clone()
                .unwrap_or_else(|| "Sign in to sync orders & presence".to_owned()),
            if market.authenticated {
                theme.palette.success
            } else {
                theme.palette.muted
            },
            theme,
        ))
        .child(kpi_card_with_icon(
            nav_icon(catalog, NavEntry::Market, 18.0, theme.palette.primary),
            "ACTIVE ORDERS",
            market.my_orders.len().to_string(),
            format!("{} Riven contracts", market.my_riven_contracts.len()),
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card(
            IconName::Bell,
            "MARKET ALERTS",
            alerts.rules.len().to_string(),
            format!("{} recent hit(s)", alerts.hits.len()),
            theme.palette.accent,
            theme,
        ));

    let mut root = div().w_full().flex().flex_col().gap(px(10.0)).child(kpis);
    if tab == MarketTab::Browse {
        root = root.flex_1().min_h_0();
    }
    if market.incomplete_bulk_intents > 0 {
        root = root.child(
            div()
                .p(px(10.0))
                .rounded(theme.radius_md())
                .bg(theme.palette.warning.with_alpha(0.12))
                .border_1()
                .border_color(theme.palette.warning.with_alpha(0.40))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.palette.warning.to_gpui_rgb())
                .child(format!(
                    "BulkSellWorkbench: {} unfinished intent(s) pending reconciliation",
                    market.incomplete_bulk_intents
                )),
        );
    }

    let missing_icons = Vec::new();
    let q = search_query.trim().to_ascii_lowercase();

    match tab {
        MarketTab::Browse => {
            let tradable_indices: Vec<usize> = catalog
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| it.tradable || it.ducats.is_some())
                .filter(|(_, it)| {
                    q.is_empty()
                        || it.name_en.to_ascii_lowercase().contains(&q)
                        || it.category.to_ascii_lowercase().contains(&q)
                })
                .map(|(idx, _)| idx)
                .collect();

            let grid_el: AnyElement = if tradable_indices.is_empty() {
                empty_state_panel(
                    IconName::Store,
                    "No Matching Tradable Items",
                    "Sync Catalog or adjust your search query.",
                    theme,
                )
            } else {
                let cols = responsive_grid_columns(content_width_px, 310.0, 5)
                    .min(tradable_indices.len().max(1) as u16);
                let cols_usize = usize::from(cols.max(1));
                let row_count = tradable_indices.len().div_ceil(cols_usize);
                let tradable_indices = Arc::new(tradable_indices);
                let catalog = Arc::clone(catalog);
                let sb_theme = theme.clone();
                let theme = theme.clone();
                let scroll_handle = browse_scroll.clone();

                virtual_scroll_viewport(
                    uniform_list(
                        "market-browse-virtual-grid",
                        row_count,
                        cx.processor(move |this, range: Range<usize>, _window, cx| {
                            let mut batch_icons = Vec::new();
                            let mut rendered_rows = Vec::with_capacity(range.len());

                            for row_idx in range {
                                let start = row_idx * cols_usize;
                                let end = (start + cols_usize).min(tradable_indices.len());
                                if start >= end {
                                    continue;
                                }
                                let slice = &tradable_indices[start..end];
                                let row_cols = slice.len() as u16;
                                let mut grid_row =
                                    div().w_full().grid().grid_cols(row_cols).gap(px(8.0));
                                for (col_offset, &item_idx) in slice.iter().enumerate() {
                                    let Some(item) = catalog.items.get(item_idx) else {
                                        continue;
                                    };
                                    let idx = start + col_offset;
                                    let path_str = item.internal_path.as_str();
                                    let accent = category_accent(&item.category, &theme);
                                    let inspect_path = item.internal_path.clone();
                                    let inspect_item = item.clone();

                                    let art_el: AnyElement = if let Some(local_path) =
                                        resolve_item_icon(&catalog, path_str, &mut batch_icons)
                                    {
                                        img(local_path.clone())
                                            .size(px(48.0))
                                            .object_fit(ObjectFit::Contain)
                                            .into_any_element()
                                    } else {
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(38.0))
                                            .rounded(theme.radius_sm())
                                            .bg(accent.with_alpha(0.14))
                                            .border_1()
                                            .border_color(accent.with_alpha(0.32))
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(accent.to_gpui_rgb())
                                            .child(WarMonImageCache::fallback_glyph(&item.category))
                                            .into_any_element()
                                    };

                                    let mut meta_row = div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .min_w_0()
                                        .overflow_hidden();
                                    if item.vaulted {
                                        meta_row = meta_row.child(subtle_tag(
                                            "Vaulted",
                                            theme.semantic.badge_vaulted,
                                            Some(game_icon(
                                                &catalog,
                                                "foundry_vault",
                                                IconName::Package,
                                                11.0,
                                                theme.semantic.badge_vaulted,
                                            )),
                                        ));
                                    }
                                    meta_row = meta_row.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(item.category.clone()),
                                    );

                                    let price_el: AnyElement = if let Some(d) = item.ducats {
                                        currency_readout(
                                            &catalog,
                                            "ducats",
                                            IconName::Sparkles,
                                            d.to_string(),
                                            theme.semantic.currency_ducats,
                                            theme.semantic.currency_ducats,
                                            14.0,
                                        )
                                    } else {
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child("—")
                                            .into_any_element()
                                    };

                                    grid_row = grid_row.child(
                                        div()
                                            .id(format!("mkt-browse-{idx}"))
                                            .cursor_pointer()
                                            .w_full()
                                            .h(px(76.0))
                                            .min_w_0()
                                            .flex()
                                            .flex_row()
                                            .items_stretch()
                                            .rounded(theme.radius_md())
                                            .bg(theme.palette.surface.to_gpui_rgb())
                                            .border_1()
                                            .border_color(if item.vaulted {
                                                theme.semantic.badge_vaulted.with_alpha(0.32)
                                            } else {
                                                theme.hairline_border()
                                            })
                                            .hover(|s| {
                                                s.bg(theme.palette.elevated.to_gpui_rgb())
                                                    .border_color(theme.strong_border())
                                            })
                                            .overflow_hidden()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_inspector(
                                                    InspectorTarget::ItemDetail {
                                                        internal_path: inspect_path.clone(),
                                                        item: Some(inspect_item.clone()),
                                                    },
                                                    cx,
                                                );
                                            }))
                                            .child(artwork_bay(art_el, 74.0, None, &theme))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .justify_between()
                                                    .px(px(12.0))
                                                    .py(px(10.0))
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap(px(8.0))
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_sm()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(
                                                                        theme
                                                                            .palette
                                                                            .foreground
                                                                            .to_gpui_rgb(),
                                                                    )
                                                                    .child(item.name_en.clone()),
                                                            )
                                                            .child(price_el),
                                                    )
                                                    .child(meta_row),
                                            ),
                                    );
                                }
                                rendered_rows.push(
                                    div()
                                        .w_full()
                                        .pb(px(8.0))
                                        .child(grid_row)
                                        .into_any_element(),
                                );
                            }

                            if !batch_icons.is_empty() {
                                this.enqueue_missing_icons(batch_icons);
                            }
                            rendered_rows
                        }),
                    ),
                    &scroll_handle,
                    &sb_theme,
                    false,
                )
                .into_any_element()
            };

            let mut ayatan_strip = div()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(theme.radius_md())
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(game_icon(
                            catalog,
                            "endo",
                            IconName::Zap,
                            13.0,
                            theme.semantic.currency_endo,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child("Ayatan Endo/p:"),
                        ),
                );
            for row in ayatan_endo_per_plat_rows().into_iter().take(5) {
                let short_name = row
                    .sculpture_name
                    .trim_start_matches("Ayatan ")
                    .trim_end_matches(" Sculpture");
                ayatan_strip = ayatan_strip.child(subtle_tag(
                    format!("{short_name} {:.0}/p", row.endo_per_plat),
                    theme.palette.primary,
                    None,
                ));
            }

            root = root.child(grid_el).child(ayatan_strip);
        }
        MarketTab::Sell | MarketTab::Buy => {
            let side = if tab == MarketTab::Sell {
                "sell"
            } else {
                "buy"
            };
            let title = if tab == MarketTab::Sell {
                "Sell Orders (Inventory-Backed · Reprice Floors)"
            } else {
                "Buy Orders"
            };
            let mut panel = section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::Market, 16.0, theme.palette.primary),
                title,
                None,
            );
            let matching: Vec<&MyMarketOrder> = market
                .my_orders
                .iter()
                .filter(|o| o.order_type == side)
                .collect();
            if matching.is_empty() {
                panel = panel.child(empty_state_with_icon(
                    nav_icon(catalog, NavEntry::Market, 22.0, theme.palette.muted),
                    format!("No Active {side} Orders"),
                    "Connect your warframe.market account to view and manage live orders.",
                    theme,
                ));
            } else {
                for (idx, order) in matching.iter().enumerate() {
                    let backing = check_order_backing(order, inv);
                    let badge_el = match backing {
                        OrderBackingStatus::Backed => status_pill("Backed", theme.palette.success),
                        OrderBackingStatus::AmberShort { owned, listed } => {
                            status_pill(format!("Short {owned}/{listed}"), theme.palette.warning)
                        }
                        OrderBackingStatus::RedMissing { listed } => {
                            status_pill(format!("Missing 0/{listed}"), theme.palette.danger)
                        }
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

                    panel = panel.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(order.variant.market_slug.as_str().replace('_', " ")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.semantic.currency_plat.to_gpui_rgb())
                                    .child(format!(
                                        "{}p × {} (floor {reprice_hint})",
                                        order.platinum, order.quantity
                                    )),
                            )
                            .child(badge_el),
                    );
                }
            }
            root = root.child(panel);
        }
        MarketTab::MyRivens => {
            let mut panel = section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::Rivens, 16.0, theme.palette.primary),
                "My Riven Contracts (Inventory-Match Verified)",
                None,
            );
            if market.my_riven_contracts.is_empty() {
                panel = panel.child(empty_state_with_icon(
                    nav_icon(catalog, NavEntry::Rivens, 22.0, theme.palette.muted),
                    "No Active Riven Contracts",
                    "Your listed warframe.market Riven auctions appear here with inventory verification.",
                    theme,
                ));
            } else {
                for (idx, c) in market.my_riven_contracts.iter().enumerate() {
                    let matched = inv.rivens.iter().any(|r| {
                        r.weapon_slug
                            .as_deref()
                            .is_some_and(|w| w.eq_ignore_ascii_case(&c.weapon_slug))
                    });
                    panel = panel.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{} — {}", c.weapon_slug, c.riven_name)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.semantic.currency_plat.to_gpui_rgb())
                                    .child(format!(
                                        "Start {}p · Buyout {}",
                                        c.starting_price.unwrap_or(0),
                                        c.buyout_price
                                            .map_or_else(|| "Open".to_owned(), |p| format!("{p}p"))
                                    )),
                            )
                            .child(status_pill(
                                if matched { "In Inventory" } else { "Missing!" },
                                if matched {
                                    theme.palette.success
                                } else {
                                    theme.palette.danger
                                },
                            )),
                    );
                }
            }
            root = root.child(panel);
        }
        MarketTab::Alerts => {
            let mut panel = section_panel(theme, IconName::Bell, "Market Alert Rules", None);
            if alerts.rules.is_empty() {
                panel = panel.child(empty_state(
                    IconName::Bell,
                    "No Alert Rules Configured",
                    "Create price-threshold rules to receive desktop toasts and audio alerts on deals.",
                    theme,
                ));
            } else {
                for (idx, rule) in alerts.rules.iter().enumerate() {
                    panel = panel.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{} · {}", rule.id, rule.kind)),
                            )
                            .child(status_pill(
                                if rule.enabled { "Active" } else { "Paused" },
                                if rule.enabled {
                                    theme.palette.success
                                } else {
                                    theme.palette.muted
                                },
                            )),
                    );
                }
            }
            root = root.child(panel);
        }
    }

    (root.into_any_element(), missing_icons)
}
