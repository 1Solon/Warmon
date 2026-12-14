//! WFHelper-style 10-tab `Inventory` view:
//! Compact Value Strip, 10 category tabs, single-line Search/Sort/Filter toolbar,
//! signature high-density Warframe Item Card Grid + List view toggle, local DE item artwork,
//! 8-rule `Safe-to-Sell` pills, and click-to-inspect drawer.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{
    InventoryHolding, SafeToSellItemInput, SafeToSellRules, evaluate_safe_to_sell,
};

use crate::components::{
    InspectorTarget, category_accent, empty_state, format_compact, format_int, game_icon,
    item_artwork, section_panel, status_pill, table_row_shell, ui_icon,
};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;
use crate::views::{InventorySortCol, InventoryViewState};

pub const INVENTORY_TABS: [&str; 10] = [
    "Everything",
    "All Parts",
    "Relics",
    "Mods",
    "Arcanes",
    "Full Sets",
    "Equipment",
    "Pets",
    "Resources",
    "Misc",
];

fn matches_inventory_tab(tab_idx: usize, holding: &InventoryHolding, cat_category: &str) -> bool {
    let h_cat = holding.category.to_ascii_lowercase();
    let c_cat = cat_category.to_ascii_lowercase();
    let path = holding.internal_path.as_str().to_ascii_lowercase();
    match tab_idx {
        1 => {
            h_cat.contains("prime")
                || h_cat.contains("blueprint")
                || h_cat.contains("recipe")
                || c_cat.contains("prime")
                || c_cat.contains("blueprint")
                || path.contains("blueprint")
                || path.contains("/prime")
        }
        2 => h_cat.contains("relic") || c_cat.contains("relic") || path.contains("voidprojection"),
        3 => h_cat.contains("mod") || c_cat == "mod" || path.contains("/upgrades/mods/"),
        4 => {
            h_cat.contains("arcane")
                || c_cat.contains("arcane")
                || path.contains("/cosmeticenhancers/")
        }
        5 => path.contains("prime") && (h_cat.contains("prime") || c_cat.contains("prime")),
        6 => {
            matches!(
                h_cat.as_str(),
                "warframe"
                    | "suit"
                    | "weapon"
                    | "primary"
                    | "secondary"
                    | "melee"
                    | "longguns"
                    | "pistols"
                    | "spaceguns"
                    | "spacemelee"
                    | "equipment"
            ) || matches!(
                c_cat.as_str(),
                "warframe" | "primary" | "secondary" | "melee" | "weapon" | "archgun" | "archmelee"
            )
        }
        7 => {
            h_cat.contains("pet")
                || h_cat.contains("sentinel")
                || h_cat.contains("kubrow")
                || h_cat.contains("kavat")
                || c_cat == "companion"
        }
        8 => h_cat.contains("resource") || c_cat == "resource" || path.contains("/resources/"),
        9 => {
            !matches_inventory_tab(1, holding, cat_category)
                && !matches_inventory_tab(2, holding, cat_category)
                && !matches_inventory_tab(3, holding, cat_category)
                && !matches_inventory_tab(4, holding, cat_category)
                && !matches_inventory_tab(6, holding, cat_category)
                && !matches_inventory_tab(7, holding, cat_category)
                && !matches_inventory_tab(8, holding, cat_category)
        }
        _ => true,
    }
}

struct EnrichedRow<'a> {
    holding: &'a InventoryHolding,
    display_name: String,
    category: String,
    ducats: i32,
    vaulted: bool,
    sellable: i64,
}

#[allow(clippy::too_many_arguments)]
pub fn render_inventory_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    view_state: &InventoryViewState,
    search_slot: AnyElement,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    // Compute per-tab counts once
    let mut tab_counts = [0usize; 10];
    let mut cat_cache: HashMap<&str, &str> = HashMap::with_capacity(inv.holdings.len());
    for h in &inv.holdings {
        let cat_str = catalog
            .lookup_item(h.internal_path.as_str())
            .map_or(h.category.as_str(), |it| it.category.as_str());
        cat_cache.insert(h.internal_path.as_str(), cat_str);
        tab_counts[0] += 1;
        for (idx, count) in tab_counts.iter_mut().enumerate().skip(1) {
            if matches_inventory_tab(idx, h, cat_str) {
                *count += 1;
            }
        }
    }

    // Filter, enrich, and sort holdings
    let rules = SafeToSellRules::default();
    let q = view_state.search_query.trim().to_ascii_lowercase();
    let mut rows: Vec<EnrichedRow<'_>> = inv
        .holdings
        .iter()
        .filter_map(|h| {
            let cat_item = catalog.lookup_item(h.internal_path.as_str());
            let category = cat_item.map_or_else(|| h.category.clone(), |it| it.category.clone());
            if !matches_inventory_tab(view_state.active_tab, h, &category) {
                return None;
            }
            let display_name = catalog.display_name_for(h.internal_path.as_str());
            if !q.is_empty()
                && !display_name.to_ascii_lowercase().contains(&q)
                && !category.to_ascii_lowercase().contains(&q)
                && !h.internal_path.as_str().to_ascii_lowercase().contains(&q)
            {
                return None;
            }
            let ducats = cat_item.and_then(|i| i.ducats).unwrap_or(0);
            let vaulted = cat_item.is_some_and(|i| i.vaulted);
            let tradable = cat_item.is_some_and(|i| i.tradable)
                || ducats > 0
                || matches!(category.as_str(), "PrimePart" | "Mod" | "Arcane" | "Relic");
            let sellable = if tradable {
                evaluate_safe_to_sell(
                    &rules,
                    &SafeToSellItemInput {
                        owned_total: h.quantity,
                        equipped_count: i64::from(h.equipped),
                        leveled_count: if h.mod_rank > 0 { h.quantity } else { 0 },
                        ..Default::default()
                    },
                )
                .sellable
            } else {
                0
            };
            if view_state.safe_to_sell_only && sellable <= 0 {
                return None;
            }
            if view_state.vaulted_only && !vaulted {
                return None;
            }
            if view_state.tradable_only && !tradable {
                return None;
            }
            Some(EnrichedRow {
                holding: h,
                display_name,
                category,
                ducats,
                vaulted,
                sellable,
            })
        })
        .collect();

    rows.sort_by(|a, b| {
        let ord = match view_state.sort_col {
            InventorySortCol::Name => a
                .display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase()),
            InventorySortCol::Category => a.category.cmp(&b.category),
            InventorySortCol::Quantity => a.holding.quantity.cmp(&b.holding.quantity),
            InventorySortCol::Ducats => a
                .ducats
                .cmp(&b.ducats)
                .then_with(|| a.holding.quantity.cmp(&b.holding.quantity)),
            InventorySortCol::Sellable => a.sellable.cmp(&b.sellable),
        };
        if view_state.sort_desc {
            ord.reverse()
        } else {
            ord
        }
    });

    let total_matched = rows.len();
    let total_ducats_matched: i64 = rows
        .iter()
        .map(|r| i64::from(r.ducats) * r.holding.quantity.max(0))
        .sum();
    let sellable_items_count = rows.iter().filter(|r| r.sellable > 0).count();

    // 1. Compact WFHelper Value Strip (keeps items immediately visible above the fold!)
    let val_chip = |icon_key: &str,
                    fallback: IconName,
                    label: &str,
                    value: String,
                    color: crate::theme::HexColor| {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .child(game_icon(catalog, icon_key, fallback, 16.0, color))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(color.to_gpui_rgb())
                    .child(value),
            )
    };

    let value_strip = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(val_chip(
                    "platinum",
                    IconName::Coins,
                    "Plat",
                    format!("{}p", format_int(inv.currencies.platinum)),
                    theme.semantic.currency_plat,
                ))
                .child(val_chip(
                    "ducats",
                    IconName::Sparkles,
                    "Ducats",
                    format_int(inv.currencies.ducats),
                    theme.semantic.currency_ducats,
                ))
                .child(val_chip(
                    "credits",
                    IconName::Coins,
                    "Credits",
                    format_compact(inv.currencies.regular_credits),
                    theme.semantic.currency_credits,
                ))
                .child(val_chip(
                    "endo",
                    IconName::Zap,
                    "Endo",
                    format_compact(inv.currencies.endo),
                    theme.semantic.currency_endo,
                ))
                .child(val_chip(
                    "aya",
                    IconName::Sparkles,
                    "Aya",
                    format_int(inv.currencies.aya),
                    theme.semantic.currency_aya,
                )),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    format!("In-View: {}d", format_int(total_ducats_matched)),
                    theme.semantic.currency_ducats,
                ))
                .child(status_pill(
                    format!("{sellable_items_count} Safe-to-Sell"),
                    theme.palette.success,
                )),
        );

    // 2. Interactive 10-tab strip (WFHelper golden accent underline style)
    let mut tabs_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(4.0))
        .p(px(5.0))
        .rounded(px(10.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border());
    for (idx, tab) in INVENTORY_TABS.iter().enumerate() {
        let active = view_state.active_tab == idx;
        let count = tab_counts[idx];
        tabs_bar = tabs_bar.child(
            div()
                .id(format!("inv-tab-{idx}"))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(if active {
                    theme.palette.primary.with_alpha(0.16)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.strong_border()
                } else {
                    theme.bg_deep().to_hsla()
                })
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(theme.palette.surface.to_gpui_rgb())
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.inventory.active_tab = idx;
                    this.view_states.inventory.visible_limit = 120;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            theme.palette.primary.to_gpui_rgb()
                        } else {
                            theme.palette.foreground.to_gpui_rgb()
                        })
                        .child(*tab),
                )
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(999.0))
                        .bg(theme.palette.surface.to_gpui_rgb())
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(count.to_string()),
                ),
        );
    }

    // 3. Search + Grid/List Switch + Sort + Filters Toolbar
    let toggle_chip = |id: &'static str, label: &'static str, active: bool| {
        div()
            .id(id)
            .cursor_pointer()
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(if active {
                theme.palette.primary.with_alpha(0.18)
            } else {
                theme.palette.surface.to_hsla()
            })
            .border_1()
            .border_color(if active {
                theme.strong_border()
            } else {
                theme.hairline_border()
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
            .child(label)
    };

    let sort_pill = |id: &'static str, label: &'static str, col: InventorySortCol| {
        let active = view_state.sort_col == col;
        let arrow = if active {
            if view_state.sort_desc { " ↓" } else { " ↑" }
        } else {
            ""
        };
        div()
            .id(id)
            .cursor_pointer()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(if active {
                theme.palette.elevated.to_gpui_rgb()
            } else {
                theme.bg_deep().to_gpui_rgb()
            })
            .border_1()
            .border_color(if active {
                theme.strong_border()
            } else {
                theme.hairline_border()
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
                theme.palette.muted.to_gpui_rgb()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.view_states.inventory.sort_col == col {
                    this.view_states.inventory.sort_desc = !this.view_states.inventory.sort_desc;
                } else {
                    this.view_states.inventory.sort_col = col;
                    this.view_states.inventory.sort_desc =
                        !matches!(col, InventorySortCol::Name | InventorySortCol::Category);
                }
                cx.notify();
            }))
            .child(format!("{label}{arrow}"))
    };

    let grid_mode = view_state.grid_mode;
    let view_switch = div()
        .flex()
        .flex_row()
        .rounded(px(7.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .overflow_hidden()
        .child(
            div()
                .id("inv-view-grid")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .px(px(9.0))
                .py(px(6.0))
                .bg(if grid_mode {
                    theme.palette.primary.with_alpha(0.20)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_states.inventory.grid_mode = true;
                    cx.notify();
                }))
                .child(ui_icon(
                    IconName::LayoutGrid,
                    14.0,
                    if grid_mode {
                        theme.palette.primary
                    } else {
                        theme.palette.muted
                    },
                )),
        )
        .child(
            div()
                .id("inv-view-list")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .px(px(9.0))
                .py(px(6.0))
                .bg(if grid_mode {
                    theme.bg_deep().to_hsla()
                } else {
                    theme.palette.primary.with_alpha(0.20)
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_states.inventory.grid_mode = false;
                    cx.notify();
                }))
                .child(ui_icon(
                    IconName::LayoutList,
                    14.0,
                    if grid_mode {
                        theme.palette.muted
                    } else {
                        theme.palette.primary
                    },
                )),
        );

    let toolbar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(div().flex_1().min_w(px(220.0)).child(search_slot))
        .child(view_switch)
        .child(sort_pill("inv-sort-qty", "Qty", InventorySortCol::Quantity))
        .child(sort_pill("inv-sort-name", "Name", InventorySortCol::Name))
        .child(sort_pill(
            "inv-sort-ducats",
            "Ducats",
            InventorySortCol::Ducats,
        ))
        .child(
            toggle_chip(
                "inv-filter-safe",
                "Safe to Sell",
                view_state.safe_to_sell_only,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_states.inventory.safe_to_sell_only =
                    !this.view_states.inventory.safe_to_sell_only;
                cx.notify();
            })),
        )
        .child(
            toggle_chip("inv-filter-tradable", "Tradable", view_state.tradable_only).on_click(
                cx.listener(|this, _, _, cx| {
                    this.view_states.inventory.tradable_only =
                        !this.view_states.inventory.tradable_only;
                    cx.notify();
                }),
            ),
        )
        .child(
            toggle_chip("inv-filter-vaulted", "Vaulted", view_state.vaulted_only).on_click(
                cx.listener(|this, _, _, cx| {
                    this.view_states.inventory.vaulted_only =
                        !this.view_states.inventory.vaulted_only;
                    cx.notify();
                }),
            ),
        );

    // 4. Render Card Grid (WFHelper default!) OR Dense List
    let mut missing_icons = Vec::new();
    let limit = view_state.visible_limit;

    let content_el: AnyElement = if rows.is_empty() {
        section_panel(
            theme,
            IconName::Package,
            format!("{} (0 items)", INVENTORY_TABS[view_state.active_tab]),
            None,
        )
        .child(empty_state(
            IconName::Package,
            if inv.holdings.is_empty() {
                "Inventory Empty"
            } else {
                "No Matching Holdings"
            },
            if inv.holdings.is_empty() {
                i18n.t(MsgKey::InventoryEmptyBody)
            } else {
                "Adjust your search query, tab, or filter chips."
            },
            theme,
        ))
        .into_any_element()
    } else if grid_mode {
        let mut grid = div().flex().flex_row().flex_wrap().gap(px(10.0));
        for (idx, row) in rows.iter().take(limit).enumerate() {
            let path_str = row.holding.internal_path.as_str();
            if catalog.local_icon_for(path_str).is_none() {
                missing_icons.push(path_str.to_owned());
            }
            let accent = category_accent(&row.category, theme);
            let inspect_path = row.holding.internal_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();

            let mut meta_parts = Vec::new();
            if row.holding.mod_rank > 0 {
                meta_parts.push(format!("R{}", row.holding.mod_rank));
            }
            if !row.holding.subtype.is_empty() {
                meta_parts.push(row.holding.subtype.clone());
            }
            if let Some(forma) = row.holding.forma_count
                && forma > 0
            {
                meta_parts.push(format!("{forma}F"));
            }
            if row.holding.equipped {
                meta_parts.push("Equipped".to_owned());
            }
            let sub_meta = meta_parts.join(" · ");

            let art_hero: AnyElement = if let Some(local_path) = catalog.local_icon_for(path_str) {
                img(local_path.clone())
                    .size(px(68.0))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(46.0))
                    .rounded(px(8.0))
                    .bg(accent.with_alpha(0.14))
                    .border_1()
                    .border_color(accent.with_alpha(0.35))
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .text_color(accent.to_gpui_rgb())
                    .child(WarMonImageCache::fallback_glyph(&row.category))
                    .into_any_element()
            };

            grid = grid.child(
                div()
                    .id(format!("inv-card-{idx}"))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .w(px(174.0))
                    .min_h(px(192.0))
                    .rounded(px(10.0))
                    .bg(theme.palette.surface.to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| {
                        s.bg(theme.palette.elevated.to_gpui_rgb())
                            .border_color(theme.strong_border())
                    })
                    .overflow_hidden()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_inspector(
                            InspectorTarget::ItemDetail {
                                internal_path: inspect_path.clone(),
                                item: inspect_item.clone(),
                            },
                            cx,
                        );
                    }))
                    // Artwork header showcase (deep obsidian well with overlay qty/status badges)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .h(px(94.0))
                            .w_full()
                            .bg(theme.bg_deep().to_gpui_rgb())
                            .border_b_1()
                            .border_color(theme.hairline_border())
                            .child(art_hero)
                            .child(
                                // Top bar inside showcase: vaulted/sell badge left, qty right
                                div()
                                    .absolute()
                                    .top(px(6.0))
                                    .left(px(6.0))
                                    .right(px(6.0))
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .items_center()
                                    .child(if row.vaulted {
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.semantic.badge_vaulted.with_alpha(0.22))
                                            .border_1()
                                            .border_color(
                                                theme.semantic.badge_vaulted.with_alpha(0.5),
                                            )
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.semantic.badge_vaulted.to_gpui_rgb())
                                            .child("V")
                                            .into_any_element()
                                    } else if row.sellable > 0 {
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(theme.palette.success.with_alpha(0.18))
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.palette.success.to_gpui_rgb())
                                            .child(format!("+{}", row.sellable))
                                            .into_any_element()
                                    } else {
                                        div().into_any_element()
                                    })
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(5.0))
                                            .bg(theme.palette.surface.with_alpha(0.92))
                                            .border_1()
                                            .border_color(theme.hairline_border())
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.palette.foreground.to_gpui_rgb())
                                            .child(format!("×{}", format_compact(row.holding.quantity))),
                                    ),
                            ),
                    )
                    // Card title + micro meta
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .p(px(9.0))
                            .flex_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(row.display_name.clone()),
                            )
                            .child(if sub_meta.is_empty() {
                                div().into_any_element()
                            } else {
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(sub_meta)
                                    .into_any_element()
                            }),
                    )
                    // Card footer: Category + Ducats
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px(px(9.0))
                            .py(px(6.0))
                            .bg(theme.bg_deep().with_alpha(0.45))
                            .border_t_1()
                            .border_color(theme.hairline_border())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(accent.to_gpui_rgb())
                                    .child(row.category.clone()),
                            )
                            .child(if row.ducats > 0 {
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(game_icon(
                                        catalog,
                                        "ducats",
                                        IconName::Sparkles,
                                        12.0,
                                        theme.semantic.currency_ducats,
                                    ))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(
                                                theme.semantic.currency_ducats.to_gpui_rgb(),
                                            )
                                            .child(row.ducats.to_string()),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .text_xs()
                                    .text_color(if row.sellable > 0 {
                                        theme.palette.success.to_gpui_rgb()
                                    } else {
                                        theme.palette.muted.to_gpui_rgb()
                                    })
                                    .child(if row.sellable > 0 { "Safe" } else { "Keep" })
                                    .into_any_element()
                            }),
                    ),
            );
        }

        let mut wrap = div().flex().flex_col().gap(px(12.0)).child(grid);
        if total_matched > limit {
            let remaining = total_matched - limit;
            wrap = wrap.child(
                div().flex().justify_center().pt(px(4.0)).child(
                    div()
                        .id("inv-show-more")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(16.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(theme.palette.surface.to_gpui_rgb())
                        .border_1()
                        .border_color(theme.strong_border())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.visible_limit += 120;
                            cx.notify();
                        }))
                        .child(ui_icon(IconName::ChevronDown, 14.0, theme.palette.primary))
                        .child(format!("Load 120 More ({remaining} remaining)")),
                ),
            );
        }
        wrap.into_any_element()
    } else {
        let mut panel = section_panel(
            theme,
            IconName::Package,
            format!(
                "{} ({} items)",
                INVENTORY_TABS[view_state.active_tab],
                format_int(total_matched as i64)
            ),
            Some(status_pill(
                format!("{} Ducat Value", format_int(total_ducats_matched)),
                theme.semantic.currency_ducats,
            )),
        );
        for (idx, row) in rows.iter().take(limit).enumerate() {
            let path_str = row.holding.internal_path.as_str();
            if catalog.local_icon_for(path_str).is_none() {
                missing_icons.push(path_str.to_owned());
            }
            let sell_str = row.sellable.to_string();
            let sell_badge = if row.sellable > 0 {
                status_pill(
                    i18n.tf(MsgKey::InventorySafeCount, &[("count", &sell_str)]),
                    theme.palette.success,
                )
            } else {
                status_pill(i18n.t(MsgKey::InventoryReserved), theme.palette.warning)
            };
            let inspect_path = row.holding.internal_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();

            panel = panel.child(
                table_row_shell(idx, theme)
                    .id(format!("inv-row-{idx}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_inspector(
                            InspectorTarget::ItemDetail {
                                internal_path: inspect_path.clone(),
                                item: inspect_item.clone(),
                            },
                            cx,
                        );
                    }))
                    .child(item_artwork(catalog, path_str, &row.category, 34.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.display_name.clone()),
                    )
                    .child(div().w(px(108.0)).child(status_pill(
                        row.category.clone(),
                        category_accent(&row.category, theme),
                    )))
                    .child(
                        div()
                            .w(px(80.0))
                            .text_right()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("×{}", format_int(row.holding.quantity))),
                    )
                    .child(
                        div()
                            .w(px(74.0))
                            .flex()
                            .flex_row()
                            .justify_end()
                            .items_center()
                            .gap(px(4.0))
                            .text_xs()
                            .text_color(theme.semantic.currency_ducats.to_gpui_rgb())
                            .child(if row.ducats > 0 {
                                format!("{}d", row.ducats)
                            } else {
                                "—".to_owned()
                            }),
                    )
                    .child(div().w(px(124.0)).flex().justify_end().child(sell_badge)),
            );
        }
        panel.into_any_element()
    };

    let root = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(value_strip)
        .child(tabs_bar)
        .child(toolbar)
        .child(content_el)
        .into_any_element();

    (root, missing_icons)
}
