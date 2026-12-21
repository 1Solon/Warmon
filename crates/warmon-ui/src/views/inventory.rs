//! Square, responsive `Inventory` view:
//! - Compact header (`Inventory` title + `Estimated value` Platinum & `Ducats` totals)
//! - 6 official-icon category tabs (`All parts`, `Relics`, `Mods`, `Arcanes`, `Misc`, `Sets`)
//!   paired with Search, collapsible `Filters`, and `Amount`/sort selector
//! - Virtualized responsive `1fr` CSS Grid of sharp square horizontal item cards with a slight
//!   uniform gap that expand/contract edge-to-edge with zero trailing gaps, vault & metadata
//!   tags, and `Trade ->` quick jump.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled, StyledImage, div, img, px,
    uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState, MarketState};
use warmon_domain::{CatalogItem, InternalPath, InventoryHolding};

use crate::components::{
    ButtonVariant, InspectorTarget, anchored_popover, artwork_bay, category_accent,
    compact_action_button, currency_readout, dismiss_backdrop, empty_state_panel, format_compact,
    format_int, game_icon, ghost_tab, header_stat, header_stats_row, popover_check_row,
    popover_header, popover_option_row, subtle_tag, toolbar_button, toolbar_row, ui_icon,
    view_header, virtual_scroll_viewport,
};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;
use crate::views::{InventoryCategoryTab, InventorySortCol, InventoryViewState};

enum CategoryIconSource {
    Game(&'static str),
    Bundled(&'static str),
}

const INVENTORY_CATEGORIES: [(InventoryCategoryTab, &str, CategoryIconSource, IconName); 6] = [
    (
        InventoryCategoryTab::AllParts,
        "All parts",
        CategoryIconSource::Game("cat_all"),
        IconName::Infinity,
    ),
    (
        InventoryCategoryTab::Relics,
        "Relics",
        CategoryIconSource::Bundled("nav/relics.png"),
        IconName::Sparkles,
    ),
    (
        InventoryCategoryTab::Mods,
        "Mods",
        CategoryIconSource::Game("inv_cat_mods_v2"),
        IconName::Layers,
    ),
    (
        InventoryCategoryTab::Arcanes,
        "Arcanes",
        CategoryIconSource::Game("inv_cat_arcanes_v2"),
        IconName::Gem,
    ),
    (
        InventoryCategoryTab::Misc,
        "Misc",
        CategoryIconSource::Game("inv_cat_misc_v2"),
        IconName::Package,
    ),
    (
        InventoryCategoryTab::Sets,
        "Sets",
        CategoryIconSource::Game("inv_cat_sets_v2"),
        IconName::Boxes,
    ),
];

/// Compute responsive column count (`1..=6`) from available horizontal content width so cards
/// expand and contract smoothly while keeping generous breathing room and zero trailing gaps.
pub fn inventory_grid_columns(content_width_px: f32) -> u16 {
    if content_width_px < 700.0 {
        1
    } else if content_width_px < 1040.0 {
        2
    } else if content_width_px < 1420.0 {
        3
    } else if content_width_px < 1800.0 {
        4
    } else if content_width_px < 2180.0 {
        5
    } else {
        6
    }
}

/// Partition `total_items` across full `cols`-wide rows plus an optional final partial row
/// (`rem` columns) so every row expands edge-to-edge with zero empty grid cells.
pub fn grid_row_partition(total_items: usize, target_cols: u16) -> (u16, usize, u16) {
    let cols = target_cols.max(1);
    if total_items == 0 {
        return (cols, 0, 0);
    }
    let cols_usize = usize::from(cols);
    if total_items <= cols_usize {
        return (total_items as u16, total_items, 0);
    }
    let rem = total_items % cols_usize;
    let full_count = total_items - rem;
    (cols, full_count, rem as u16)
}

fn is_relic_holding(holding: &InventoryHolding, cat_category: &str) -> bool {
    let h_cat = holding.category.to_ascii_lowercase();
    let c_cat = cat_category.to_ascii_lowercase();
    let path = holding.internal_path.as_str().to_ascii_lowercase();
    h_cat.contains("relic") || c_cat.contains("relic") || path.contains("voidprojection")
}

fn is_mod_holding(holding: &InventoryHolding, cat_category: &str) -> bool {
    let h_cat = holding.category.to_ascii_lowercase();
    let c_cat = cat_category.to_ascii_lowercase();
    let path = holding.internal_path.as_str().to_ascii_lowercase();
    h_cat.contains("mod")
        || h_cat.contains("rawupgrade")
        || c_cat == "mod"
        || path.contains("/upgrades/mods/")
}

fn is_arcane_holding(holding: &InventoryHolding, cat_category: &str) -> bool {
    let h_cat = holding.category.to_ascii_lowercase();
    let c_cat = cat_category.to_ascii_lowercase();
    let path = holding.internal_path.as_str().to_ascii_lowercase();
    h_cat.contains("arcane") || c_cat.contains("arcane") || path.contains("/cosmeticenhancers/")
}

fn is_part_or_blueprint_holding(
    holding: &InventoryHolding,
    cat_category: &str,
    display_name: &str,
) -> bool {
    if is_relic_holding(holding, cat_category)
        || is_mod_holding(holding, cat_category)
        || is_arcane_holding(holding, cat_category)
    {
        return false;
    }
    let h_cat = holding.category.to_ascii_lowercase();
    let c_cat = cat_category.to_ascii_lowercase();
    let path = holding.internal_path.as_str().to_ascii_lowercase();
    let name = display_name.to_ascii_lowercase();

    if h_cat.contains("prime")
        || h_cat.contains("blueprint")
        || h_cat.contains("recipe")
        || h_cat.contains("part")
        || h_cat.contains("component")
        || c_cat.contains("prime")
        || c_cat.contains("blueprint")
        || c_cat.contains("part")
        || path.contains("blueprint")
        || path.contains("/recipes/")
        || path.contains("/weaponparts/")
        || name.contains("blueprint")
    {
        return true;
    }

    // Special tradable weapon/landing-craft/archwing parts stored under MiscItems
    // (e.g. Ambassador Stock/Barrel/Receiver, War Hilt, Braton Vandal Receiver, Mandonel Barrel).
    let part_suffixes = [
        " barrel",
        " receiver",
        " stock",
        " blade",
        " hilt",
        " handle",
        " link",
        " pouch",
        " stars",
        " gauntlet",
        " grip",
        " string",
        " upper limb",
        " lower limb",
        " head",
        " boot",
        " guard",
        " disc",
        " ornament",
        " motor",
        " subcortex",
        " carapace",
        " cerebrum",
        " systems",
        " chassis",
        " neuroptics",
        " fuselage",
        " engines",
        " avionics",
        " harness",
        " wings",
    ];
    part_suffixes.iter().any(|suffix| name.ends_with(suffix))
}

fn matches_inventory_tab(
    tab: InventoryCategoryTab,
    holding: &InventoryHolding,
    cat_category: &str,
    display_name: &str,
) -> bool {
    match tab {
        InventoryCategoryTab::AllParts => {
            is_part_or_blueprint_holding(holding, cat_category, display_name)
        }
        InventoryCategoryTab::Relics => is_relic_holding(holding, cat_category),
        InventoryCategoryTab::Mods => is_mod_holding(holding, cat_category),
        InventoryCategoryTab::Arcanes => is_arcane_holding(holding, cat_category),
        InventoryCategoryTab::Misc => {
            !is_relic_holding(holding, cat_category)
                && !is_mod_holding(holding, cat_category)
                && !is_arcane_holding(holding, cat_category)
                && !is_part_or_blueprint_holding(holding, cat_category, display_name)
        }
        InventoryCategoryTab::Sets => false,
    }
}

fn is_common_raw_resource(path: &str, category: &str) -> bool {
    let low = path.to_ascii_lowercase();
    let cat = category.to_ascii_lowercase();
    cat == "resource"
        || low.contains("/orokincell")
        || low.contains("/alloyplate")
        || low.contains("/salvage")
        || low.contains("/ferrite")
        || low.contains("/rubedo")
        || low.contains("/nano")
        || low.contains("/plastids")
        || low.contains("/polymer")
        || low.contains("/circuits")
        || low.contains("/cryotic")
        || low.contains("/oxium")
        || low.contains("/nitain")
        || low.contains("/tellurium")
        || low.contains("/argon")
        || low.contains("/kuva")
        || low.contains("/controlmodule")
        || low.contains("/morphics")
        || low.contains("/neural")
        || low.contains("/neurode")
        || low.contains("/gallium")
}

struct InventoryCardRow {
    internal_path: InternalPath,
    display_name: String,
    subtitle_meta: String,
    category: String,
    quantity: i64,
    qty_badge: String,
    plat_unit: Option<i64>,
    ducats: i32,
    vaulted: bool,
    tradable: bool,
    is_blueprint: bool,
    is_prime: bool,
    listed_qty: i64,
    listed_plat: i64,
    inspect_item: Option<CatalogItem>,
}

fn build_order_index(market: &MarketState) -> HashMap<(String, i32), (i64, i64)> {
    let mut map: HashMap<(String, i32), (i64, i64)> = HashMap::new();
    for o in &market.my_orders {
        if o.order_type != "sell" {
            continue;
        }
        let key = (
            o.variant.market_slug.as_str().to_owned(),
            o.variant.mod_rank,
        );
        let entry = map.entry(key).or_insert((0, o.platinum));
        entry.0 += o.quantity.max(0);
        entry.1 = entry.1.min(o.platinum);
    }
    map
}

fn lookup_listed(
    order_index: &HashMap<(String, i32), (i64, i64)>,
    slug: Option<&str>,
    mod_rank: i32,
) -> (i64, i64) {
    let Some(s) = slug else {
        return (0, 0);
    };
    order_index
        .get(&(s.to_owned(), mod_rank))
        .or_else(|| order_index.get(&(s.to_owned(), -1)))
        .copied()
        .unwrap_or((0, 0))
}

fn build_sets_rows(
    inv: &InventoryState,
    catalog: &CatalogState,
    market: &MarketState,
    order_index: &HashMap<(String, i32), (i64, i64)>,
) -> Vec<InventoryCardRow> {
    let mut owned_qty: HashMap<&str, i64> = HashMap::with_capacity(inv.holdings.len());
    for h in &inv.holdings {
        *owned_qty.entry(h.internal_path.as_str()).or_insert(0) += h.quantity.max(0);
    }

    let mut rows = Vec::new();
    let mut seen_results: HashSet<String> = HashSet::new();

    for recipe in catalog.recipes.iter() {
        let res_path = recipe.result_path.as_str();
        let res_item = catalog.lookup_item(res_path);
        let res_name = catalog.display_name_for(res_path);
        let is_prime = res_name.to_ascii_lowercase().contains("prime")
            || res_path.to_ascii_lowercase().contains("prime");
        if !is_prime && !res_item.is_some_and(|i| i.tradable) {
            continue;
        }
        if !seen_results.insert(res_path.to_owned()) {
            continue;
        }

        // Collect required tradable / blueprint parts for this set.
        let mut required_parts: Vec<(&str, i64)> = Vec::new();
        required_parts.push((recipe.recipe_path.as_str(), 1));
        for ing in &recipe.ingredients {
            let ing_str = ing.ingredient_path.as_str();
            let ing_cat = catalog
                .lookup_item(ing_str)
                .map_or("", |i| i.category.as_str());
            if is_common_raw_resource(ing_str, ing_cat) {
                continue;
            }
            required_parts.push((ing_str, ing.count.max(1)));
        }
        if required_parts.len() < 2 {
            continue;
        }

        let mut owned_parts = 0usize;
        let mut complete_sets = i64::MAX;
        let mut set_ducats = 0i32;
        let mut sum_part_plat = 0i64;
        let mut all_parts_priced = true;

        for &(part_path, needed) in &required_parts {
            let have = owned_qty.get(part_path).copied().unwrap_or(0);
            if have >= needed {
                owned_parts += 1;
            }
            complete_sets = complete_sets.min(have / needed.max(1));
            if let Some(p_item) = catalog.lookup_item(part_path) {
                set_ducats = set_ducats.saturating_add(p_item.ducats.unwrap_or(0) * needed as i32);
                if let Some(p_slug) = p_item.extra.get("wfm_slug").and_then(|v| v.as_str())
                    && let Some(p_plat) = market.primary_plat_for(p_slug, -1, "")
                {
                    sum_part_plat += p_plat * needed;
                } else {
                    all_parts_priced = false;
                }
            } else {
                all_parts_priced = false;
            }
        }

        if owned_parts == 0 {
            continue;
        }
        if complete_sets == i64::MAX {
            complete_sets = 0;
        }

        let set_slug = format!(
            "{}_set",
            res_name
                .trim()
                .to_ascii_lowercase()
                .replace([' ', '-'], "_")
                .replace('&', "and")
        );
        let plat_unit = market
            .primary_plat_for(&set_slug, -1, "")
            .or_else(|| (all_parts_priced && sum_part_plat > 0).then_some(sum_part_plat));

        let (listed_qty, listed_plat) = lookup_listed(order_index, Some(&set_slug), -1);

        let total_parts = required_parts.len();
        let qty_badge = if complete_sets > 0 {
            format!("x{}", format_compact(complete_sets))
        } else {
            format!("{owned_parts}/{total_parts}")
        };
        let subtitle_meta = if complete_sets > 0 {
            format!("{owned_parts}/{total_parts} parts")
        } else {
            format!(
                "Missing {} part(s)",
                total_parts.saturating_sub(owned_parts)
            )
        };

        rows.push(InventoryCardRow {
            internal_path: recipe.result_path.clone(),
            display_name: format!("{res_name} Set"),
            subtitle_meta,
            category: res_item.map_or_else(|| "PrimeSet".to_owned(), |i| i.category.clone()),
            quantity: complete_sets,
            qty_badge,
            plat_unit,
            ducats: set_ducats,
            vaulted: res_item.is_some_and(|i| i.vaulted),
            tradable: true,
            is_blueprint: false,
            is_prime,
            listed_qty,
            listed_plat,
            inspect_item: res_item.cloned(),
        });
    }

    // Fallback when catalog recipes are sparse: group owned Prime parts by "<Name> Prime".
    if rows.is_empty() {
        let mut grouped: BTreeMap<String, Vec<(&InventoryHolding, String, i32, bool)>> =
            BTreeMap::new();
        for h in &inv.holdings {
            let name = catalog.display_name_for(h.internal_path.as_str());
            let low = name.to_ascii_lowercase();
            if let Some(idx) = low.find(" prime") {
                let set_name = name[..idx + " prime".len()].trim().to_owned();
                let cat_item = catalog.lookup_item(h.internal_path.as_str());
                grouped.entry(set_name).or_default().push((
                    h,
                    name,
                    cat_item.and_then(|i| i.ducats).unwrap_or(0),
                    cat_item.is_some_and(|i| i.vaulted),
                ));
            }
        }
        for (set_name, parts) in grouped {
            let Some((first_h, _, _, _)) = parts.first() else {
                continue;
            };
            let min_qty = parts
                .iter()
                .map(|(h, _, _, _)| h.quantity)
                .min()
                .unwrap_or(0);
            let total_ducats: i32 = parts.iter().map(|(_, _, d, _)| *d).sum();
            let vaulted = parts.iter().any(|(_, _, _, v)| *v);
            rows.push(InventoryCardRow {
                internal_path: first_h.internal_path.clone(),
                display_name: format!("{set_name} Set"),
                subtitle_meta: format!("{} owned parts", parts.len()),
                category: "PrimeSet".to_owned(),
                quantity: min_qty,
                qty_badge: format!("x{}", format_compact(min_qty)),
                plat_unit: None,
                ducats: total_ducats,
                vaulted,
                tradable: true,
                is_blueprint: false,
                is_prime: true,
                listed_qty: 0,
                listed_plat: 0,
                inspect_item: catalog.lookup_item(first_h.internal_path.as_str()).cloned(),
            });
        }
    }

    rows
}

#[allow(clippy::too_many_arguments)]
pub fn render_inventory_view(
    inv: &InventoryState,
    catalog: &Arc<CatalogState>,
    market: &MarketState,
    view_state: &InventoryViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let order_index = build_order_index(market);

    // Build rows for active category tab (Sets is assembled from recipes; other tabs filter holdings).
    let raw_rows: Vec<InventoryCardRow> = if view_state.active_tab == InventoryCategoryTab::Sets {
        build_sets_rows(inv, catalog, market, &order_index)
    } else {
        inv.holdings
            .iter()
            .filter_map(|h| {
                let path_str = h.internal_path.as_str();
                let cat_item = catalog.lookup_item(path_str);
                let category =
                    cat_item.map_or_else(|| h.category.clone(), |it| it.category.clone());
                let display_name = catalog.display_name_for(path_str);

                if !matches_inventory_tab(view_state.active_tab, h, &category, &display_name) {
                    return None;
                }

                let ducats = cat_item.and_then(|i| i.ducats).unwrap_or(0);
                let vaulted = cat_item.is_some_and(|i| i.vaulted);
                let tradable = cat_item.is_some_and(|i| i.tradable)
                    || ducats > 0
                    || matches!(
                        view_state.active_tab,
                        InventoryCategoryTab::Relics
                            | InventoryCategoryTab::Mods
                            | InventoryCategoryTab::Arcanes
                    );
                let wfm_slug = cat_item
                    .and_then(|i| i.extra.get("wfm_slug"))
                    .and_then(|v| v.as_str());
                let plat_unit = wfm_slug
                    .and_then(|slug| market.primary_plat_for(slug, h.mod_rank, h.subtype.as_str()));

                let (listed_qty, listed_plat) = lookup_listed(&order_index, wfm_slug, h.mod_rank);

                let mut meta_parts = Vec::new();
                if h.mod_rank > 0 {
                    meta_parts.push(format!("Rank {}", h.mod_rank));
                }
                if !h.subtype.is_empty() && !h.subtype.eq_ignore_ascii_case("intact") {
                    meta_parts.push(h.subtype.clone());
                }
                if h.equipped {
                    meta_parts.push("Equipped".to_owned());
                }

                let name_low = display_name.to_ascii_lowercase();
                let is_blueprint = name_low.contains("blueprint")
                    || path_str.to_ascii_lowercase().contains("blueprint")
                    || path_str.to_ascii_lowercase().contains("/recipes/");
                let is_prime =
                    name_low.contains("prime") || path_str.to_ascii_lowercase().contains("prime");

                Some(InventoryCardRow {
                    internal_path: h.internal_path.clone(),
                    display_name,
                    subtitle_meta: meta_parts.join(" · "),
                    category,
                    quantity: h.quantity,
                    qty_badge: format!("×{}", format_compact(h.quantity)),
                    plat_unit,
                    ducats,
                    vaulted,
                    tradable,
                    is_blueprint,
                    is_prime,
                    listed_qty,
                    listed_plat,
                    inspect_item: cat_item.cloned(),
                })
            })
            .collect()
    };

    // Apply search and filter chips.
    let q = view_state.search_query.trim().to_ascii_lowercase();

    let mut rows: Vec<InventoryCardRow> = raw_rows
        .into_iter()
        .filter(|r| {
            if !q.is_empty()
                && !r.display_name.to_ascii_lowercase().contains(&q)
                && !r.category.to_ascii_lowercase().contains(&q)
                && !r.internal_path.as_str().to_ascii_lowercase().contains(&q)
            {
                return false;
            }
            if view_state.vaulted_only && !r.vaulted {
                return false;
            }
            if view_state.unvaulted_only && r.vaulted {
                return false;
            }
            if view_state.tradable_only && !r.tradable {
                return false;
            }
            if view_state.blueprints_only && !r.is_blueprint {
                return false;
            }
            if view_state.prime_only && !r.is_prime {
                return false;
            }
            true
        })
        .collect();

    rows.sort_by(|a, b| {
        let ord = match view_state.sort_col {
            InventorySortCol::Amount => a
                .quantity
                .cmp(&b.quantity)
                .then_with(|| b.ducats.cmp(&a.ducats))
                .then_with(|| {
                    b.display_name
                        .to_ascii_lowercase()
                        .cmp(&a.display_name.to_ascii_lowercase())
                }),
            InventorySortCol::Name => a
                .display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase()),
            InventorySortCol::Platinum => match (a.plat_unit, b.plat_unit) {
                (Some(pa), Some(pb)) => pa.cmp(&pb).then_with(|| a.quantity.cmp(&b.quantity)),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => a.quantity.cmp(&b.quantity),
            },
            InventorySortCol::Ducats => a
                .ducats
                .cmp(&b.ducats)
                .then_with(|| a.quantity.cmp(&b.quantity)),
        };
        if view_state.sort_desc {
            ord.reverse()
        } else {
            ord
        }
    });

    // Aggregate header totals over matched items.
    let mut est_plat_total = 0i64;
    let mut any_priced = false;
    let mut ducats_total = 0i64;
    for r in &rows {
        let qty = r.quantity.max(0);
        if let Some(p) = r.plat_unit {
            any_priced = true;
            est_plat_total = est_plat_total.saturating_add(p.saturating_mul(qty));
        }
        if r.ducats > 0 {
            ducats_total = ducats_total.saturating_add(i64::from(r.ducats).saturating_mul(qty));
        }
    }

    let est_plat_text = if any_priced {
        format_int(est_plat_total)
    } else {
        "—".to_owned()
    };

    // 1. Header Row: `Inventory` left, `Estimated value` + `Ducats` right.
    let header_row = view_header(
        i18n.t(MsgKey::InventoryTitle),
        Some(
            header_stats_row()
                .child(header_stat(
                    Some(game_icon(
                        catalog,
                        "platinum",
                        IconName::Coins,
                        28.0,
                        theme.semantic.currency_plat,
                    )),
                    "Estimated value",
                    est_plat_text,
                    theme.palette.foreground,
                    theme,
                ))
                .child(header_stat(
                    Some(game_icon(
                        catalog,
                        "ducats",
                        IconName::Sparkles,
                        28.0,
                        theme.semantic.currency_ducats,
                    )),
                    "Ducats",
                    format_int(ducats_total),
                    theme.palette.foreground,
                    theme,
                ))
                .into_any_element(),
        ),
        theme,
    );

    // 2. Primary Toolbar Row: 6 Category Tabs + Search + Filters + Sort
    let mut cat_tabs = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    for (tab, label, icon_src, fallback_icon) in INVENTORY_CATEGORIES {
        let active = view_state.active_tab == tab;
        let icon_el: AnyElement = match icon_src {
            CategoryIconSource::Bundled(asset_path) => img(asset_path)
                .flex_shrink_0()
                .size(px(20.0))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            CategoryIconSource::Game(icon_key) => game_icon(
                catalog,
                icon_key,
                fallback_icon,
                20.0,
                if active {
                    theme.palette.primary
                } else {
                    theme.palette.foreground
                },
            ),
        };
        cat_tabs = cat_tabs.child(
            ghost_tab(
                format!("inv-cat-{label}"),
                label,
                Some(icon_el),
                active,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view_states.inventory.active_tab = tab;
                this.view_states
                    .inventory
                    .scroll_handle
                    .scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            })),
        );
    }

    let active_filter_count = usize::from(view_state.vaulted_only)
        + usize::from(view_state.unvaulted_only)
        + usize::from(view_state.tradable_only)
        + usize::from(view_state.blueprints_only)
        + usize::from(view_state.prime_only);

    let filters_btn = toolbar_button(
        "inv-filters-btn",
        if active_filter_count > 0 {
            format!("Filters ({active_filter_count})")
        } else {
            "Filters".to_owned()
        },
        Some(ui_icon(IconName::Funnel, 13.0, theme.palette.foreground)),
        None,
        view_state.filters_open || active_filter_count > 0,
        theme,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.inventory.filters_open = !this.view_states.inventory.filters_open;
        if this.view_states.inventory.filters_open {
            this.view_states.inventory.sort_menu_open = false;
        }
        cx.notify();
    }));

    let mut filters_anchor = div().relative().child(filters_btn);
    if view_state.filters_open {
        let reset_slot = (active_filter_count > 0).then(|| {
            compact_action_button(
                "inv-f-clear",
                "Reset",
                Some(ui_icon(IconName::X, 11.0, theme.palette.danger)),
                ButtonVariant::Danger,
                theme,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_states.inventory.vaulted_only = false;
                this.view_states.inventory.unvaulted_only = false;
                this.view_states.inventory.tradable_only = false;
                this.view_states.inventory.blueprints_only = false;
                this.view_states.inventory.prime_only = false;
                cx.notify();
            }))
            .into_any_element()
        });

        let popover_body = div()
            .child(popover_header("Filters", reset_slot, theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .py(px(4.0))
                    .child(
                        popover_check_row(
                            "inv-f-vaulted",
                            "Vaulted",
                            view_state.vaulted_only,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.vaulted_only =
                                !this.view_states.inventory.vaulted_only;
                            if this.view_states.inventory.vaulted_only {
                                this.view_states.inventory.unvaulted_only = false;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "inv-f-unvaulted",
                            "Unvaulted",
                            view_state.unvaulted_only,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.unvaulted_only =
                                !this.view_states.inventory.unvaulted_only;
                            if this.view_states.inventory.unvaulted_only {
                                this.view_states.inventory.vaulted_only = false;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "inv-f-tradable",
                            "Tradable",
                            view_state.tradable_only,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.tradable_only =
                                !this.view_states.inventory.tradable_only;
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "inv-f-blueprints",
                            "Blueprints",
                            view_state.blueprints_only,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.blueprints_only =
                                !this.view_states.inventory.blueprints_only;
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "inv-f-prime",
                            "Prime only",
                            view_state.prime_only,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.inventory.prime_only =
                                !this.view_states.inventory.prime_only;
                            cx.notify();
                        })),
                    ),
            );

        filters_anchor = filters_anchor.child(anchored_popover(
            "inv-filters-popover",
            240.0,
            popover_body,
            theme,
        ));
    }

    let sort_btn = toolbar_button(
        "inv-sort-btn",
        view_state.sort_col.label(),
        Some(ui_icon(
            if view_state.sort_desc {
                IconName::ListFilter
            } else {
                IconName::SortAscending
            },
            14.0,
            theme.palette.foreground,
        )),
        Some(ui_icon(IconName::ChevronDown, 13.0, theme.palette.muted)),
        view_state.sort_menu_open,
        theme,
    )
    .min_w(px(148.0))
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.inventory.sort_menu_open = !this.view_states.inventory.sort_menu_open;
        if this.view_states.inventory.sort_menu_open {
            this.view_states.inventory.filters_open = false;
        }
        cx.notify();
    }));

    let mut sort_anchor = div().relative().child(sort_btn);
    if view_state.sort_menu_open {
        let mut sort_list = div().flex().flex_col().py(px(4.0));
        for col in InventorySortCol::ALL {
            let active = view_state.sort_col == col;
            sort_list = sort_list.child(
                popover_option_row(format!("inv-sort-opt-{col:?}"), col.label(), active, theme)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.view_states.inventory.sort_col == col {
                            this.view_states.inventory.sort_desc =
                                !this.view_states.inventory.sort_desc;
                        } else {
                            this.view_states.inventory.sort_col = col;
                            this.view_states.inventory.sort_desc =
                                !matches!(col, InventorySortCol::Name);
                        }
                        this.view_states.inventory.sort_menu_open = false;
                        cx.notify();
                    })),
            );
        }

        let sort_body = div()
            .child(popover_header("Sort by", None, theme))
            .child(sort_list)
            .child(
                div()
                    .id("inv-sort-dir")
                    .cursor_pointer()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(8.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_t_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_states.inventory.sort_desc =
                            !this.view_states.inventory.sort_desc;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child("Direction"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.primary.to_gpui_rgb())
                                    .child(if view_state.sort_desc {
                                        "Descending"
                                    } else {
                                        "Ascending"
                                    }),
                            )
                            .child(ui_icon(
                                if view_state.sort_desc {
                                    IconName::ArrowDown
                                } else {
                                    IconName::ArrowUp
                                },
                                12.0,
                                theme.palette.primary,
                            )),
                    ),
            );

        sort_anchor = sort_anchor.child(anchored_popover(
            "inv-sort-popover",
            210.0,
            sort_body,
            theme,
        ));
    }

    let primary_toolbar = toolbar_row(
        cat_tabs.into_any_element(),
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .flex_1()
                .min_w(px(320.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .max_w(px(280.0))
                        .child(search_slot),
                )
                .child(filters_anchor)
                .child(sort_anchor)
                .into_any_element(),
        ),
        theme,
    );

    // 3. Virtualized Square Responsive Card Grid (loads/unloads rows strictly on scroll!)
    let content_el: AnyElement = if rows.is_empty() {
        empty_state_panel(
            IconName::Package,
            if inv.holdings.is_empty() {
                "Inventory Empty"
            } else {
                "No Matching Items"
            },
            if inv.holdings.is_empty() {
                i18n.t(MsgKey::InventoryEmptyBody)
            } else {
                "Adjust your search query, category tab, or active filters."
            },
            theme,
        )
    } else {
        let cols = inventory_grid_columns(content_width_px).min(rows.len().max(1) as u16);
        let cols_usize = usize::from(cols.max(1));
        let row_count = rows.len().div_ceil(cols_usize);
        let rows = Arc::new(rows);
        let catalog = Arc::clone(catalog);
        let sb_theme = theme.clone();
        let theme = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        let list = uniform_list(
            "inv-virtual-grid",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let mut batch_icons = Vec::new();
                let mut rendered_rows = Vec::with_capacity(range.len());

                for row_idx in range {
                    let start = row_idx * cols_usize;
                    let end = (start + cols_usize).min(rows.len());
                    if start >= end {
                        continue;
                    }
                    let slice = &rows[start..end];
                    let row_cols = slice.len() as u16;
                    let mut grid_row = div().w_full().grid().grid_cols(row_cols).gap(px(8.0));

                    for (col_offset, row) in slice.iter().enumerate() {
                        let idx = start + col_offset;
                        let path_str = row.internal_path.as_str();
                        if catalog.local_icon_for(path_str).is_none() {
                            batch_icons.push(path_str.to_owned());
                        }
                        let accent = category_accent(&row.category, &theme);
                        let inspect_path = row.internal_path.clone();
                        let inspect_item = row.inspect_item.clone();
                        let trade_query = row.display_name.clone();

                        let art_el: AnyElement =
                            if let Some(local_path) = catalog.local_icon_for(path_str) {
                                img(local_path.clone())
                                    .size(px(52.0))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else if path_str.contains("/AbilityOverrides/") {
                                game_icon(
                                    &catalog,
                                    "foundry_helminth",
                                    IconName::Sparkles,
                                    38.0,
                                    theme.palette.danger,
                                )
                            } else if row.is_blueprint
                                && catalog.lookup_icon_sources(path_str) == (None, None)
                            {
                                game_icon(
                                    &catalog,
                                    "foundry_blueprint",
                                    IconName::Package,
                                    40.0,
                                    theme.palette.primary,
                                )
                            } else {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(40.0))
                                    .bg(accent.with_alpha(0.14))
                                    .border_1()
                                    .border_color(accent.with_alpha(0.32))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(accent.to_gpui_rgb())
                                    .child(WarMonImageCache::fallback_glyph(&row.category))
                                    .into_any_element()
                            };

                        // Full-bleed recessed left artwork bay matching Mastery & Relics cards.
                        let art_bay =
                            artwork_bay(art_el, 74.0, Some(row.qty_badge.clone()), &theme);

                        // Clean inline currency readout (no heavy nested boxes).
                        let mut price_strip = div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .flex_shrink_0();

                        let show_plat =
                            row.plat_unit.is_some() || (row.tradable && row.ducats == 0);
                        if show_plat {
                            let plat_label =
                                row.plat_unit.map_or_else(|| "—".to_owned(), format_int);
                            let has_price = row.plat_unit.is_some();
                            price_strip = price_strip.child(currency_readout(
                                &catalog,
                                "platinum",
                                IconName::Coins,
                                plat_label,
                                if has_price {
                                    theme.palette.foreground
                                } else {
                                    theme.palette.muted
                                },
                                theme.semantic.currency_plat,
                                15.0,
                            ));
                        }

                        if row.ducats > 0 {
                            price_strip = price_strip.child(currency_readout(
                                &catalog,
                                "ducats",
                                IconName::Sparkles,
                                row.ducats.to_string(),
                                theme.semantic.currency_ducats,
                                theme.semantic.currency_ducats,
                                15.0,
                            ));
                        }

                        let card_border = if row.listed_qty > 0 {
                            theme.palette.accent.with_alpha(0.45)
                        } else if row.vaulted {
                            theme.semantic.badge_vaulted.with_alpha(0.32)
                        } else {
                            theme.hairline_border()
                        };

                        let mut meta_row = div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden();

                        let mut has_tag = false;
                        if row.listed_qty > 0 {
                            has_tag = true;
                            meta_row = meta_row.child(subtle_tag(
                                format!("Listed ×{} · {}p", row.listed_qty, row.listed_plat),
                                theme.palette.accent,
                                None,
                            ));
                        }

                        if row.vaulted {
                            has_tag = true;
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

                        let subtitle_text = if !row.subtitle_meta.is_empty() {
                            Some(row.subtitle_meta.clone())
                        } else if !has_tag {
                            let cat_label = match row.category.as_str() {
                                "PrimePart" => "Prime Part",
                                "PrimeSet" => "Prime Set",
                                other => other,
                            };
                            Some(cat_label.to_owned())
                        } else {
                            None
                        };

                        if let Some(sub) = subtitle_text {
                            meta_row = meta_row.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(sub),
                            );
                        }

                        let mut bottom_row = div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(meta_row);

                        if row.tradable {
                            bottom_row = bottom_row.child(
                                compact_action_button(
                                    format!("inv-trade-{idx}"),
                                    "Trade",
                                    None,
                                    ButtonVariant::Primary,
                                    &theme,
                                )
                                .child(ui_icon(IconName::ArrowRight, 11.0, theme.palette.primary))
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_item_in_market(trade_query.clone(), window, cx);
                                    },
                                )),
                            );
                        }

                        grid_row = grid_row.child(
                            div()
                                .id(format!("inv-card-{idx}"))
                                .cursor_pointer()
                                .w_full()
                                .h(px(76.0))
                                .min_w_0()
                                .flex()
                                .flex_row()
                                .items_stretch()
                                .bg(theme.palette.surface.to_gpui_rgb())
                                .border_1()
                                .border_color(card_border)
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
                                .child(art_bay)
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
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(
                                                            theme.palette.foreground.to_gpui_rgb(),
                                                        )
                                                        .child(row.display_name.clone()),
                                                )
                                                .child(price_strip),
                                        )
                                        .child(bottom_row),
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
        );
        virtual_scroll_viewport(list, &scroll_handle, &sb_theme, true).into_any_element()
    };

    let mut root = div()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(header_row)
        .child(primary_toolbar)
        .child(content_el);

    if view_state.filters_open || view_state.sort_menu_open {
        root = root.child(dismiss_backdrop("inv-overlay-backdrop").on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.view_states.inventory.filters_open = false;
                this.view_states.inventory.sort_menu_open = false;
                cx.notify();
            }),
        ));
    }

    (root.into_any_element(), Vec::new())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn sample_holding(path: &str, category: &str, qty: i64) -> InventoryHolding {
        InventoryHolding {
            internal_path: InternalPath::normalize_lossy(path),
            item_oid: String::new(),
            category: category.to_owned(),
            mod_rank: -1,
            subtype: String::new(),
            quantity: qty,
            xp: None,
            forma_count: None,
            polarized: None,
            equipped: false,
            extra: Value::Null,
        }
    }

    #[test]
    fn grid_columns_scale_smoothly_across_viewport_widths() {
        assert_eq!(inventory_grid_columns(480.0), 1);
        assert_eq!(inventory_grid_columns(800.0), 2);
        assert_eq!(inventory_grid_columns(1200.0), 3);
        assert_eq!(inventory_grid_columns(1600.0), 4);
        assert_eq!(inventory_grid_columns(1950.0), 5);
        assert_eq!(inventory_grid_columns(2300.0), 6);
    }

    #[test]
    fn grid_partition_leaves_zero_empty_cells() {
        assert_eq!(grid_row_partition(0, 3), (3, 0, 0));
        assert_eq!(grid_row_partition(2, 3), (2, 2, 0));
        assert_eq!(grid_row_partition(60, 3), (3, 60, 0));
        assert_eq!(grid_row_partition(60, 4), (4, 60, 0));
        assert_eq!(grid_row_partition(60, 5), (5, 60, 0));
        assert_eq!(grid_row_partition(5, 3), (3, 3, 2));
        assert_eq!(grid_row_partition(7, 3), (3, 6, 1));
    }

    #[test]
    fn tab_classification_routes_parts_relics_mods_arcanes_and_misc() {
        let stock = sample_holding("/Lotus/Types/Items/MiscItems/AmbassadorStock", "Misc", 14);
        assert!(matches_inventory_tab(
            InventoryCategoryTab::AllParts,
            &stock,
            "Misc",
            "Ambassador Stock"
        ));
        assert!(!matches_inventory_tab(
            InventoryCategoryTab::Misc,
            &stock,
            "Misc",
            "Ambassador Stock"
        ));

        let relic = sample_holding(
            "/Lotus/Types/Game/Projections/T4VoidProjectionA",
            "Relic",
            5,
        );
        assert!(matches_inventory_tab(
            InventoryCategoryTab::Relics,
            &relic,
            "Relic",
            "Axi A1 Relic"
        ));

        let mod_h = sample_holding("/Lotus/Upgrades/Mods/Rifle/WeaponDamageAmountMod", "Mod", 8);
        assert!(matches_inventory_tab(
            InventoryCategoryTab::Mods,
            &mod_h,
            "Mod",
            "Serration"
        ));

        let arcane = sample_holding(
            "/Lotus/Upgrades/CosmeticEnhancers/Utility/GolemArcaneEnergize",
            "Arcane",
            2,
        );
        assert!(matches_inventory_tab(
            InventoryCategoryTab::Arcanes,
            &arcane,
            "Arcane",
            "Arcane Energize"
        ));

        let cell = sample_holding("/Lotus/Types/Items/MiscItems/OrokinCell", "Resource", 90);
        assert!(matches_inventory_tab(
            InventoryCategoryTab::Misc,
            &cell,
            "Resource",
            "Orokin Cell"
        ));
    }
}
