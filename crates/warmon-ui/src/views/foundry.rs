//! AlecaFrame-style `Foundry` view:
//! - Compact single-line 8-category pill bar (`All`, `Warframe`, `Primary`, `Secondary`, `Melee`,
//!   `Modular`, `Arch`, `Companion`) + Search + collapsible `Filters` + `Crafting Now` quick view
//! - 4-column high-density Equipment & Blueprint Cards with:
//!   - Mastered warm olive-gold tint + gold border vs. Unmastered cool navy-slate card
//!   - Clickable Favorite Star + Item Name + Drop/Relic indicator
//!   - Clean transparent 3D portrait on left (with Forma badge) + 2×3 Component Blueprint Slots
//!     on right (Emerald = Owned + qty badge, Cyan = Crafting, Gold = BP owned, Dim = Missing)
//!   - Bottom status footer strip (Mastered laurel emblem, Vaulted/Helminth icon, `✓ Owned` /
//!     `✓ Ready` / live countdown)
//! - Fully memoized O(1) cache on `(inv_ptr, items_ptr, recipes_ptr)` so 1s countdown ticks and
//!   scrolling do zero recomputation.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ObjectFit, ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled, StyledImage,
    anchored, deferred, div, img, px, uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, ConfigState, InventoryState};
use warmon_domain::{CatalogItem, CatalogRecipe, FoundryStatus, evaluate_foundry_buildability};

use crate::components::{
    InspectorTarget, empty_state, format_compact, format_countdown, game_icon, item_artwork,
    section_panel, status_pill, ui_icon, virtual_scroll_viewport,
};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::{AlecaFoundryEntry, FoundryCategory, FoundryComponentSlot, FoundryViewState};

const FOUNDRY_CATEGORIES: [(FoundryCategory, &str, &str, IconName); 8] = [
    (FoundryCategory::All, "All", "cat_all", IconName::LayoutGrid),
    (
        FoundryCategory::Warframe,
        "Warframe",
        "cat_warframe",
        IconName::Shield,
    ),
    (
        FoundryCategory::Primary,
        "Primary",
        "cat_primary",
        IconName::Crosshair,
    ),
    (
        FoundryCategory::Secondary,
        "Secondary",
        "cat_secondary",
        IconName::Target,
    ),
    (
        FoundryCategory::Melee,
        "Melee",
        "cat_melee",
        IconName::Swords,
    ),
    (
        FoundryCategory::Modular,
        "Modular",
        "cat_modular",
        IconName::Layers,
    ),
    (FoundryCategory::Arch, "Arch", "cat_arch", IconName::Compass),
    (
        FoundryCategory::Companion,
        "Companion",
        "cat_companion",
        IconName::Sparkles,
    ),
];

fn classify_foundry_category(item: &CatalogItem) -> Option<FoundryCategory> {
    let p = item.internal_path.as_str();
    let cat = item.category.as_str();
    if p.contains("/Powersuits/Archwing/") || p.contains("/EntratiMech/") {
        return Some(FoundryCategory::Arch);
    }
    if p.contains("/Modular/")
        || p.contains("/Hoverboard/")
        || p.contains("/OperatorAmplifiers/")
        || p.contains("/Ostron/Melee/")
        || p.contains("/SolarisUnited/Secondary/")
        || p.contains("/SolarisUnited/Primary/")
    {
        return Some(FoundryCategory::Modular);
    }
    match cat {
        "Warframe" => Some(FoundryCategory::Warframe),
        "Primary" => Some(FoundryCategory::Primary),
        "Secondary" => Some(FoundryCategory::Secondary),
        "Melee" | "Weapon" => Some(FoundryCategory::Melee),
        "Archgun" | "Archmelee" | "Archwing" => Some(FoundryCategory::Arch),
        "Companion" | "Sentinel" | "Pet" => Some(FoundryCategory::Companion),
        _ => None,
    }
}

/// Match AlecaFrame's exact 2×3 slot order:
/// Top row: `[Main BP] [Neuroptics/Barrel] [Chassis/Receiver]`
/// Bottom row: `[Resource (Orokin Cell/Neurode)] [Systems/Stock] [Extra]`
fn slot_sort_rank(path: &str, is_main_bp: bool) -> u8 {
    if is_main_bp {
        return 0;
    }
    let low = path.to_ascii_lowercase();
    if low.contains("helmet") || low.contains("neuroptics") || low.contains("barrel") {
        1
    } else if low.contains("chassis") || low.contains("receiver") || low.contains("blade") {
        2
    } else if low.contains("systems") || low.contains("stock") || low.contains("handle") {
        4
    } else if low.contains("miscitems") || low.contains("orokincell") || low.contains("neurode") {
        3
    } else {
        5
    }
}

fn extract_prime_set_key(reward_name_lower: &str) -> Option<&str> {
    reward_name_lower
        .find(" prime")
        .map(|idx| &reward_name_lower[..idx + " prime".len()])
}

fn build_foundry_cache(
    inv: &InventoryState,
    catalog: &CatalogState,
) -> (Vec<AlecaFoundryEntry>, usize) {
    let mut pool: BTreeMap<warmon_domain::InternalPath, i64> = BTreeMap::new();
    let mut owned_forma: HashMap<&str, i32> = HashMap::new();
    for h in &inv.holdings {
        *pool.entry(h.internal_path.clone()).or_insert(0) += h.quantity;
        if let Some(f) = h.forma_count {
            let entry = owned_forma.entry(h.internal_path.as_str()).or_insert(0);
            if f > *entry {
                *entry = f;
            }
        }
    }

    let mut pending_by_path: HashMap<&str, i64> = HashMap::new();
    for p in &inv.pending_recipes {
        pending_by_path.insert(p.internal_path.as_str(), p.completion_at_ms);
    }

    let mastery_by_path: HashMap<&str, (bool, bool)> = inv
        .mastery_xp
        .iter()
        .map(|m| (m.internal_path.as_str(), (m.mastered, m.helminth_subsumed)))
        .collect();

    let recipes_by_result: BTreeMap<warmon_domain::InternalPath, CatalogRecipe> = catalog
        .recipes
        .iter()
        .map(|r| (r.result_path.clone(), r.clone()))
        .collect();

    // Derive real-time Prime Vaulted / Prime Resurgence status and owned-relic reward availability
    // directly from WFCD/DE `catalog.relics` + player holdings!
    let mut prime_vault_counts: HashMap<String, (u32, u32)> = HashMap::new();
    let mut owned_relic_rewards: HashSet<String> = HashSet::new();
    for relic in catalog.relics.iter() {
        let owns_relic = pool.get(&relic.relic_path).copied().unwrap_or(0) > 0;
        for rw in &relic.rewards {
            let low = rw.reward_name.trim().to_ascii_lowercase();
            if let Some(set_key) = extract_prime_set_key(&low) {
                let entry = prime_vault_counts
                    .entry(set_key.to_owned())
                    .or_insert((0, 0));
                if relic.vaulted {
                    entry.1 += 1;
                } else {
                    entry.0 += 1;
                }
            }
            if owns_relic {
                let trimmed = low.trim_end_matches(" blueprint").to_owned();
                owned_relic_rewards.insert(low);
                owned_relic_rewards.insert(trimmed);
            }
        }
    }

    // Deduplicate synthetic seed stubs against live DE catalog entries sharing (category, name).
    let mut best_by_key: HashMap<(u8, String), (&CatalogItem, FoundryCategory, u8)> =
        HashMap::with_capacity(1_024);
    for item in catalog.items.iter() {
        let Some(cat) = classify_foundry_category(item) else {
            continue;
        };
        let trimmed_name = item.name_en.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let has_recipe = recipes_by_result.contains_key(&item.internal_path);
        let has_live_tex = item
            .texture_path
            .as_deref()
            .is_some_and(|t| t.contains("!00_"));
        let owned = pool.get(&item.internal_path).copied().unwrap_or(0) > 0;
        let mastered = mastery_by_path
            .get(item.internal_path.as_str())
            .is_some_and(|(m, _)| *m);
        // Skip internal DE twin/dummy suits without a recipe (e.g. OrionSuit twin of Sirius & Orion)
        if cat == FoundryCategory::Warframe
            && !has_recipe
            && !owned
            && !mastered
            && !item.internal_path.as_str().contains("ExcaliburUmbra")
        {
            continue;
        }
        let score = u8::from(has_recipe) * 4 + u8::from(has_live_tex) * 2 + u8::from(owned);
        let key = (cat as u8, trimmed_name.to_ascii_lowercase());
        match best_by_key.get(&key) {
            Some((_, _, existing_score)) if *existing_score >= score => {}
            _ => {
                best_by_key.insert(key, (item, cat, score));
            }
        }
    }

    let mut entries = Vec::with_capacity(best_by_key.len());
    let mut ready_bp_count = 0usize;

    for (item, cat, _) in best_by_key.into_values() {
        let path_str = item.internal_path.as_str();
        let name_low = item.name_en.trim().to_ascii_lowercase();
        let owned = pool.get(&item.internal_path).copied().unwrap_or(0) > 0;
        let forma_count = owned_forma.get(path_str).copied().unwrap_or(0);
        let (mastered, helminth_subsumed) = mastery_by_path
            .get(path_str)
            .copied()
            .unwrap_or((false, false));

        let (vaulted, resurgence) =
            if let Some(&(unvaulted_n, vaulted_n)) = prime_vault_counts.get(name_low.as_str()) {
                if vaulted_n > 0 && unvaulted_n == 0 {
                    (true, false)
                } else if vaulted_n >= unvaulted_n.saturating_mul(2) && unvaulted_n > 0 {
                    (false, true)
                } else {
                    (item.vaulted, false)
                }
            } else {
                (item.vaulted, false)
            };

        let recipe = recipes_by_result.get(&item.internal_path);
        let recipe_path = recipe.map(|r| r.recipe_path.clone());
        let crafting_completion_ms = pending_by_path.get(path_str).copied().or_else(|| {
            recipe_path
                .as_ref()
                .and_then(|rp| pending_by_path.get(rp.as_str()).copied())
        });

        let status = if let Some(rec) = recipe {
            let is_pending = crafting_completion_ms.is_some();
            evaluate_foundry_buildability(rec, &recipes_by_result, &pool, is_pending, false)
        } else if crafting_completion_ms.is_some() {
            FoundryStatus::InProgress
        } else {
            FoundryStatus::NotReady
        };

        if matches!(
            status,
            FoundryStatus::ReadyDirect | FoundryStatus::ReadyChain | FoundryStatus::Claimable
        ) {
            ready_bp_count += 1;
        }

        // Build up to 6 AlecaFrame component slots: Slot 0 = Main Blueprint, Slots 1..5 = Ingredients.
        let mut components = Vec::new();
        if let Some(rec) = recipe {
            let bp_owned = pool.get(&rec.recipe_path).copied().unwrap_or(0);
            let bp_art = if catalog.local_icon_for(rec.recipe_path.as_str()).is_some() {
                rec.recipe_path.as_str().to_owned()
            } else {
                path_str.to_owned()
            };
            let main_bp_relic = owned_relic_rewards.contains(&format!("{name_low} blueprint"));
            components.push(FoundryComponentSlot {
                internal_path: rec.recipe_path.clone(),
                art_path: bp_art,
                needed: 1,
                owned: bp_owned,
                bp_owned: 0,
                has_owned_relic: main_bp_relic,
                crafting_completion_ms: pending_by_path.get(rec.recipe_path.as_str()).copied(),
                is_main_bp: true,
            });

            for ing in &rec.ingredients {
                let ing_str = ing.ingredient_path.as_str();
                let ing_owned = pool.get(&ing.ingredient_path).copied().unwrap_or(0);
                let sub_rec = recipes_by_result.get(&ing.ingredient_path);
                let sub_bp_owned =
                    sub_rec.map_or(0, |sr| pool.get(&sr.recipe_path).copied().unwrap_or(0));
                let sub_crafting = pending_by_path.get(ing_str).copied().or_else(|| {
                    sub_rec.and_then(|sr| pending_by_path.get(sr.recipe_path.as_str()).copied())
                });
                let art_path = if catalog.local_icon_for(ing_str).is_some() {
                    ing_str.to_owned()
                } else if let Some(sr) = sub_rec
                    && catalog.local_icon_for(sr.recipe_path.as_str()).is_some()
                {
                    sr.recipe_path.as_str().to_owned()
                } else {
                    ing_str.to_owned()
                };
                let ing_name_low = catalog.display_name_for(ing_str).to_ascii_lowercase();
                let has_relic = owned_relic_rewards.contains(&ing_name_low)
                    || owned_relic_rewards.contains(&format!("{ing_name_low} blueprint"));
                components.push(FoundryComponentSlot {
                    internal_path: ing.ingredient_path.clone(),
                    art_path,
                    needed: ing.count.max(1),
                    owned: ing_owned,
                    bp_owned: sub_bp_owned,
                    has_owned_relic: has_relic,
                    crafting_completion_ms: sub_crafting,
                    is_main_bp: false,
                });
            }

            components.sort_by_key(|s| slot_sort_rank(s.internal_path.as_str(), s.is_main_bp));
            components.truncate(6);
        }

        entries.push(AlecaFoundryEntry {
            internal_path: item.internal_path.clone(),
            recipe_path,
            name: item.name_en.clone(),
            category: cat,
            mastered,
            owned,
            vaulted,
            resurgence,
            helminth_subsumed,
            forma_count,
            status,
            crafting_completion_ms,
            components,
        });
    }

    // Alphabetical like AlecaFrame (Revenant Prime, Rhino, Rhino Prime, Saryn, Saryn Prime, Sevagoth...).
    entries.sort_by_key(|a| a.name.to_ascii_lowercase());

    (entries, ready_bp_count)
}

#[allow(clippy::too_many_arguments)]
pub fn render_foundry_view(
    inv: &Arc<InventoryState>,
    catalog: &Arc<CatalogState>,
    cfg: &ConfigState,
    view_state: &mut FoundryViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    // O(1) cache guard: recompute only when inventory or catalog snapshots actually change!
    let cache_key = (
        Arc::as_ptr(inv) as usize,
        Arc::as_ptr(&catalog.items) as usize,
        Arc::as_ptr(&catalog.recipes) as usize,
        Arc::as_ptr(&catalog.relics) as usize,
        inv.pending_recipes.len(),
    );
    if view_state.cache.key != cache_key {
        let (entries, ready_bp_count) = build_foundry_cache(inv, catalog);
        view_state.cache.key = cache_key;
        view_state.cache.ready_bp_count = ready_bp_count;
        view_state.cache.entries = entries;
    }

    let claimable_count = inv
        .pending_recipes
        .iter()
        .filter(|p| (p.completion_at_ms as u64 / 1_000) <= now_sec)
        .count();
    let active_crafts = inv.pending_recipes.len();

    // Active filter count badge for the `Filters` button.
    let active_filter_count = usize::from(view_state.ready_only)
        + usize::from(view_state.crafting_only)
        + usize::from(view_state.hide_mastered)
        + usize::from(view_state.owned_only)
        + usize::from(view_state.hide_owned)
        + usize::from(view_state.favorites_only)
        + usize::from(view_state.hide_vaulted);

    // 1. Compact AlecaFrame Foundry Header (Title + Crafting Pill)
    let crafting_only = view_state.crafting_only;
    let header_row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child("Foundry"),
                )
                .child(if view_state.cache.ready_bp_count > 0 {
                    status_pill(
                        format!("{} Craftable", view_state.cache.ready_bp_count),
                        theme.palette.success,
                    )
                } else {
                    div().into_any_element()
                }),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(if claimable_count > 0 {
                    status_pill(
                        format!("{claimable_count} Claimable"),
                        theme.palette.success,
                    )
                } else {
                    div().into_any_element()
                })
                .child(
                    div()
                        .id("af-foundry-crafting-pill")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(if crafting_only {
                            theme.palette.accent.with_alpha(0.22)
                        } else {
                            HexColor(0x001B_2130).to_hsla()
                        })
                        .border_1()
                        .border_color(if crafting_only {
                            theme.palette.accent.with_alpha(0.65)
                        } else {
                            HexColor(0x002D_364D).to_hsla()
                        })
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if crafting_only {
                            theme.palette.accent.to_gpui_rgb()
                        } else {
                            theme.palette.foreground.to_gpui_rgb()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.foundry.crafting_only =
                                !this.view_states.foundry.crafting_only;
                            cx.notify();
                        }))
                        .child(game_icon(
                            catalog,
                            "foundry_crafted",
                            IconName::Clock,
                            14.0,
                            theme.palette.accent,
                        ))
                        .child(format!("Crafting Now ({active_crafts})")),
                ),
        );

    // 2. Exact AlecaFrame 8-Category Pill Bar + Search + Filters Button
    let mut cat_tabs = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    for (cat, label, ui_key, fallback_icon) in FOUNDRY_CATEGORIES {
        let active = view_state.category == cat;
        cat_tabs = cat_tabs.child(
            div()
                .id(format!("af-foundry-cat-{label}"))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(if active {
                    HexColor(0x0034_3B5C).to_hsla()
                } else {
                    HexColor(0x0000_0000).with_alpha(0.0)
                })
                .border_1()
                .border_color(if active {
                    HexColor(0x0056_6299).to_hsla()
                } else {
                    HexColor(0x0000_0000).with_alpha(0.0)
                })
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(HexColor(0x001D_2436).to_gpui_rgb())
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.foundry.category = cat;
                    this.view_states
                        .foundry
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }))
                .child(
                    div()
                        .opacity(if active { 1.0 } else { 0.72 })
                        .child(game_icon(
                            catalog,
                            ui_key,
                            fallback_icon,
                            15.0,
                            if active {
                                HexColor(0x00C4_CCF8)
                            } else {
                                theme.palette.muted
                            },
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            HexColor(0x00FF_FFFF).to_gpui_rgb()
                        } else {
                            theme.palette.foreground.to_gpui_rgb()
                        })
                        .child(label),
                ),
        );
    }

    let filters_open = view_state.filters_open;
    let filters_btn = div()
        .id("af-foundry-filters-btn")
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .bg(if filters_open || active_filter_count > 0 {
            HexColor(0x0034_3B5C).to_hsla()
        } else {
            HexColor(0x0018_1E2C).to_hsla()
        })
        .border_1()
        .border_color(if filters_open || active_filter_count > 0 {
            HexColor(0x0056_6299).to_hsla()
        } else {
            HexColor(0x002B_3448).to_hsla()
        })
        .hover(|s| s.bg(HexColor(0x0025_2D42).to_gpui_rgb()))
        .on_click(cx.listener(|this, _, _, cx| {
            this.view_states.foundry.filters_open = !this.view_states.foundry.filters_open;
            cx.notify();
        }))
        .child(ui_icon(IconName::Layers, 13.0, theme.palette.foreground))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(if active_filter_count > 0 {
                    format!("Filters ({active_filter_count})")
                } else {
                    "Filters".to_owned()
                }),
        );

    let filter_row = |id: &'static str, label: &'static str, active: bool| {
        div()
            .id(id)
            .cursor_pointer()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .bg(if active {
                HexColor(0x0034_3B5C).to_hsla()
            } else {
                theme.palette.surface.to_hsla()
            })
            .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
            .child(
                div()
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active {
                        HexColor(0x00FF_FFFF).to_gpui_rgb()
                    } else {
                        theme.palette.muted.to_gpui_rgb()
                    })
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .bg(if active {
                        theme.palette.primary.with_alpha(0.22)
                    } else {
                        theme.bg_deep().to_hsla()
                    })
                    .border_1()
                    .border_color(if active {
                        theme.palette.primary.to_hsla()
                    } else {
                        theme.palette.border.to_hsla()
                    })
                    .children(
                        active.then(|| ui_icon(IconName::Check, 11.0, theme.palette.primary)),
                    ),
            )
    };

    let mut filters_anchor = div().relative().child(filters_btn);
    if filters_open {
        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(8.0))
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_b_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .child("Foundry Filters"),
            );
        if active_filter_count > 0 {
            header = header.child(
                div()
                    .id("af-f-clear")
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .border_1()
                    .border_color(theme.palette.danger.with_alpha(0.45))
                    .text_xs()
                    .text_color(theme.palette.danger.to_gpui_rgb())
                    .hover(|s| s.bg(theme.palette.danger.with_alpha(0.12)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_states.foundry.ready_only = false;
                        this.view_states.foundry.hide_mastered = false;
                        this.view_states.foundry.owned_only = false;
                        this.view_states.foundry.hide_owned = false;
                        this.view_states.foundry.favorites_only = false;
                        this.view_states.foundry.hide_vaulted = false;
                        cx.notify();
                    }))
                    .child(ui_icon(IconName::X, 11.0, theme.palette.danger))
                    .child("Reset"),
            );
        }

        let popover = div()
            .id("af-foundry-filters-popover")
            .w(px(240.0))
            .flex()
            .flex_col()
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.strong_border())
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .py(px(4.0))
                    .child(
                        filter_row("af-f-ready", "Ready to Build", view_state.ready_only).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.view_states.foundry.ready_only =
                                    !this.view_states.foundry.ready_only;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        filter_row(
                            "af-f-hide-mastered",
                            "Hide Mastered",
                            view_state.hide_mastered,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.foundry.hide_mastered =
                                !this.view_states.foundry.hide_mastered;
                            cx.notify();
                        })),
                    )
                    .child(
                        filter_row("af-f-owned", "Owned Only", view_state.owned_only).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.view_states.foundry.owned_only =
                                    !this.view_states.foundry.owned_only;
                                if this.view_states.foundry.owned_only {
                                    this.view_states.foundry.hide_owned = false;
                                }
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        filter_row("af-f-hide-owned", "Hide Owned", view_state.hide_owned)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_states.foundry.hide_owned =
                                    !this.view_states.foundry.hide_owned;
                                if this.view_states.foundry.hide_owned {
                                    this.view_states.foundry.owned_only = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        filter_row("af-f-favs", "Favorites Only", view_state.favorites_only)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_states.foundry.favorites_only =
                                    !this.view_states.foundry.favorites_only;
                                cx.notify();
                            })),
                    )
                    .child(
                        filter_row("af-f-vaulted", "Hide Vaulted", view_state.hide_vaulted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.view_states.foundry.hide_vaulted =
                                    !this.view_states.foundry.hide_vaulted;
                                cx.notify();
                            })),
                    ),
            );

        filters_anchor = filters_anchor.child(
            div().absolute().top_full().right_0().mt(px(4.0)).child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .snap_to_window_with_margin(px(12.0))
                        .child(popover),
                )
                .priority(20),
            ),
        );
    }

    let toolbar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .pb(px(8.0))
        .border_b_1()
        .border_color(HexColor(0x0025_2E42).to_gpui_rgb())
        .child(cat_tabs)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(210.0)).child(search_slot))
                .child(filters_anchor),
        );

    let mut missing_icons = Vec::new();

    // Optional live Crafting Now panel when toggled via `Crafting Now (17)` pill
    let crafting_drawer: Option<AnyElement> = if crafting_only && !inv.pending_recipes.is_empty() {
        let hide_claimable = cfg.config.hide_claimable;
        let mut grid = div().flex().flex_row().flex_wrap().gap(px(8.0)).p(px(12.0));
        for (idx, p) in inv.pending_recipes.iter().enumerate() {
            let ready = (p.completion_at_ms as u64 / 1_000) <= now_sec;
            if ready && hide_claimable {
                continue;
            }
            let path_str = p.internal_path.as_str();
            let art_path_str = if catalog.local_icon_for(path_str).is_some() {
                path_str
            } else if let Some(rec) = catalog
                .recipes
                .iter()
                .find(|r| r.recipe_path == p.internal_path)
            {
                rec.result_path.as_str()
            } else {
                path_str
            };
            if catalog.local_icon_for(art_path_str).is_none() {
                missing_icons.push(art_path_str.to_owned());
            }
            let name = catalog.display_name_for(path_str);
            let inspect_path = p.internal_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();

            grid = grid.child(
                div()
                    .id(format!("af-pending-{idx}"))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .w(px(262.0))
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .bg(HexColor(0x0014_1926).to_gpui_rgb())
                    .border_1()
                    .border_color(if ready {
                        theme.palette.success.with_alpha(0.50)
                    } else {
                        HexColor(0x002B_364E).to_hsla()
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
                    .child(item_artwork(
                        catalog,
                        art_path_str,
                        "Blueprint",
                        42.0,
                        theme,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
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
                            .child(div().flex().child(if ready {
                                status_pill(i18n.t(MsgKey::FoundryClaimable), theme.palette.success)
                            } else {
                                status_pill(
                                    format_countdown(p.completion_at_ms as u64, now_sec),
                                    theme.palette.accent,
                                )
                            })),
                    ),
            );
        }
        Some(
            section_panel(
                theme,
                IconName::Clock,
                format!("Active Foundry Builds ({})", inv.pending_recipes.len()),
                None,
            )
            .child(grid)
            .into_any_element(),
        )
    } else {
        None
    };

    // 3. Filter memoized AlecaFrame entries into index list for O(1) virtualized row rendering
    let q = view_state.search_query.trim().to_ascii_lowercase();
    let filtered_indices: Vec<usize> = view_state
        .cache
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            if view_state.category != FoundryCategory::All && e.category != view_state.category {
                return None;
            }
            if view_state.ready_only
                && !matches!(
                    e.status,
                    FoundryStatus::ReadyDirect
                        | FoundryStatus::ReadyChain
                        | FoundryStatus::Claimable
                )
            {
                return None;
            }
            if view_state.crafting_only
                && e.crafting_completion_ms.is_none()
                && !e
                    .components
                    .iter()
                    .any(|c| c.crafting_completion_ms.is_some())
            {
                return None;
            }
            if view_state.hide_mastered && e.mastered {
                return None;
            }
            if view_state.owned_only && !e.owned {
                return None;
            }
            if view_state.hide_owned && e.owned {
                return None;
            }
            if view_state.favorites_only && !view_state.favorites.contains(e.internal_path.as_str())
            {
                return None;
            }
            if view_state.hide_vaulted && e.vaulted {
                return None;
            }
            if !q.is_empty() && !e.name.to_ascii_lowercase().contains(&q) {
                return None;
            }
            Some(i)
        })
        .collect();

    // 4. Virtualized Foundry Card Grid (loads/unloads rows strictly on scroll!)
    let body_el: AnyElement = if filtered_indices.is_empty() {
        section_panel(theme, IconName::Hammer, "Foundry (0 matching)", None)
            .child(empty_state(
                IconName::Hammer,
                "No Matching Equipment",
                "Switch category tabs or adjust your search/filter toggles.",
                theme,
            ))
            .into_any_element()
    } else {
        let cols = ((content_width_px / 292.0).floor() as u16)
            .clamp(1, 5)
            .min(filtered_indices.len().max(1) as u16);
        let cols_usize = usize::from(cols.max(1));
        let row_count = filtered_indices.len().div_ceil(cols_usize);
        let filtered_indices = Arc::new(filtered_indices);
        let catalog = Arc::clone(catalog);
        let sb_theme = theme.clone();
        let theme = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        let list = uniform_list(
            "foundry-virtual-grid",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let mut batch_icons = Vec::new();
                let mut rendered_rows = Vec::with_capacity(range.len());

                for row_idx in range {
                    let start = row_idx * cols_usize;
                    let end = (start + cols_usize).min(filtered_indices.len());
                    if start >= end {
                        continue;
                    }
                    let mut grid_row = div().w_full().grid().grid_cols(cols).gap(px(12.0));
                    for (col_offset, &entry_idx) in filtered_indices[start..end].iter().enumerate()
                    {
                        let Some(entry) = this.view_states.foundry.cache.entries.get(entry_idx)
                        else {
                            continue;
                        };
                        let idx = start + col_offset;
                        let is_fav = this
                            .view_states
                            .foundry
                            .favorites
                            .contains(entry.internal_path.as_str());
                        grid_row = grid_row.child(render_foundry_card(
                            idx,
                            entry,
                            is_fav,
                            &catalog,
                            now_sec,
                            &theme,
                            &mut batch_icons,
                            cx,
                        ));
                    }
                    rendered_rows.push(
                        div()
                            .w_full()
                            .pb(px(12.0))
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
        virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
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
        .child(toolbar);
    if let Some(cd) = crafting_drawer {
        root = root.child(
            div()
                .id("af-crafting-drawer-scroll")
                .max_h(px(220.0))
                .overflow_y_scroll()
                .flex_shrink_0()
                .child(cd),
        );
    }
    root = root.child(body_el);

    if filters_open {
        root = root.child(
            div()
                .id("af-foundry-overlay-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.view_states.foundry.filters_open = false;
                        cx.notify();
                    }),
                ),
        );
    }

    (root.into_any_element(), missing_icons)
}

#[allow(clippy::too_many_arguments)]
fn render_foundry_card(
    idx: usize,
    entry: &AlecaFoundryEntry,
    is_fav: bool,
    catalog: &CatalogState,
    now_sec: u64,
    theme: &WarMonTheme,
    missing_icons: &mut Vec<String>,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let path_str = entry.internal_path.as_str();
    if catalog.local_icon_for(path_str).is_none() {
        missing_icons.push(path_str.to_owned());
    }
    let fav_key = path_str.to_owned();
    let inspect_path = entry.internal_path.clone();
    let inspect_item = catalog.lookup_item(path_str).cloned();

    // Exact AlecaFrame card colors: Mastered = warm olive-bronze + gold border;
    // Unmastered = deep navy-slate + cool slate border!
    let card_bg = if entry.mastered {
        HexColor(0x0026_241E)
    } else {
        HexColor(0x001B_2130)
    };
    let card_border = if entry.mastered {
        HexColor(0x008A_753E)
    } else {
        HexColor(0x002D_364D)
    };
    let card_hover_border = if entry.mastered {
        HexColor(0x00B8_9B52)
    } else {
        HexColor(0x004B_5B80)
    };

    // Left portrait (clean transparent PNG, no cramped box) + Forma badge overlay
    let portrait_img: AnyElement = if let Some(local_path) = catalog.local_icon_for(path_str) {
        img(local_path.clone())
            .size(px(88.0))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(58.0))
            .rounded(px(10.0))
            .bg(HexColor(0x0010_1522).to_gpui_rgb())
            .border_1()
            .border_color(card_border.with_alpha(0.5))
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .text_color(theme.palette.primary.to_gpui_rgb())
            .child(WarMonImageCache::fallback_glyph("Warframe"))
            .into_any_element()
    };

    let portrait_box = div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(94.0))
        .h(px(94.0))
        .child(portrait_img)
        .child(if entry.forma_count > 0 {
            div()
                .absolute()
                .bottom(px(2.0))
                .left(px(2.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .px(px(5.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(HexColor(0x000A_0D14).with_alpha(0.88))
                .border_1()
                .border_color(theme.palette.primary.with_alpha(0.45))
                .child(game_icon(
                    catalog,
                    "forma",
                    IconName::Sparkles,
                    11.0,
                    theme.palette.primary,
                ))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .child(entry.forma_count.to_string()),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        });

    // Right Component Blueprint Slots Grid (2 rows of 3 rounded-8 tiles — signature AlecaFrame!)
    let mut row_top = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(6.0));
    let mut row_bot = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(6.0));

    for (s_idx, slot) in entry.components.iter().enumerate() {
        if catalog.local_icon_for(&slot.art_path).is_none() {
            missing_icons.push(slot.art_path.clone());
        }
        let is_owned = slot.owned >= slot.needed;
        let is_crafting = slot.crafting_completion_ms.is_some();
        let has_bp = slot.bp_owned > 0;

        let (tile_bg, tile_border) = if is_crafting {
            (
                theme.palette.accent.with_alpha(0.20),
                theme.palette.accent.with_alpha(0.75),
            )
        } else if is_owned {
            (
                HexColor(0x0022_C55E).with_alpha(0.18),
                HexColor(0x0034_D399).with_alpha(0.48),
            )
        } else if has_bp {
            (
                theme.palette.primary.with_alpha(0.16),
                theme.palette.primary.with_alpha(0.55),
            )
        } else {
            (
                HexColor(0x000D_121E).with_alpha(0.65),
                HexColor(0x00FF_FFFF).with_alpha(0.08),
            )
        };

        let icon_opacity = if is_owned || is_crafting || has_bp {
            1.0
        } else {
            0.32
        };

        let slot_art: AnyElement = if slot.is_main_bp {
            // Official Warframe Blueprint schematic icon (`Blueprint.png`)!
            if let Some(bp_path) = catalog.ui_icon_for("foundry_blueprint") {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded(px(999.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(if is_owned {
                        HexColor(0x004A_D4A8).with_alpha(0.60)
                    } else if is_crafting {
                        theme.palette.accent.with_alpha(0.70)
                    } else {
                        HexColor(0x003A_5668).with_alpha(0.45)
                    })
                    .opacity(if is_owned || is_crafting { 1.0 } else { 0.48 })
                    .child(
                        img(bp_path.clone())
                            .size(px(32.0))
                            .object_fit(ObjectFit::Cover),
                    )
                    .into_any_element()
            } else {
                div()
                    .opacity(icon_opacity)
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child("BP")
                    .into_any_element()
            }
        } else if let Some(lp) = catalog.local_icon_for(&slot.art_path) {
            img(lp.clone())
                .size(px(30.0))
                .object_fit(ObjectFit::Contain)
                .opacity(icon_opacity)
                .into_any_element()
        } else {
            div()
                .opacity(icon_opacity)
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("PT")
                .into_any_element()
        };

        // Official Warframe Void Relic badge at bottom-left when player owns a Relic
        // that drops this missing Prime part!
        let relic_pip: AnyElement = if slot.has_owned_relic && !is_owned {
            div()
                .absolute()
                .bottom(px(1.0))
                .left(px(1.0))
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .rounded(px(999.0))
                .bg(HexColor(0x001E_190D).to_gpui_rgb())
                .border_1()
                .border_color(HexColor(0x00F5_C542).to_gpui_rgb())
                .child(game_icon(
                    catalog,
                    "foundry_relic_gold",
                    IconName::Flame,
                    11.0,
                    HexColor(0x00F5_C542),
                ))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        // Quantity or crafting badge in bottom-right corner
        let corner_qty: AnyElement = if is_owned {
            div()
                .absolute()
                .bottom(px(1.0))
                .right(px(2.0))
                .px(px(3.0))
                .rounded(px(3.0))
                .bg(HexColor(0x0007_0A12).with_alpha(0.90))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(HexColor(0x00FF_FFFF).to_gpui_rgb())
                .child(format_compact(slot.owned))
                .into_any_element()
        } else if has_bp {
            div()
                .absolute()
                .bottom(px(1.0))
                .right(px(2.0))
                .px(px(3.0))
                .rounded(px(3.0))
                .bg(HexColor(0x0007_0A12).with_alpha(0.90))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.primary.to_gpui_rgb())
                .child(format_compact(slot.bp_owned))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        // Top-left status pip (gold pip for BP owned / cyan clock for crafting)
        let top_pip: AnyElement = if is_crafting {
            div()
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .size(px(7.0))
                .rounded(px(999.0))
                .bg(theme.palette.accent.to_gpui_rgb())
                .into_any_element()
        } else if has_bp && !is_owned {
            div()
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .size(px(7.0))
                .rounded(px(999.0))
                .bg(theme.palette.primary.to_gpui_rgb())
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let tile = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(42.0))
            .rounded(px(8.0))
            .bg(tile_bg)
            .border_1()
            .border_color(tile_border)
            .overflow_hidden()
            .child(slot_art)
            .child(top_pip)
            .child(relic_pip)
            .child(corner_qty);

        if s_idx < 3 {
            row_top = row_top.child(tile);
        } else {
            row_bot = row_bot.child(tile);
        }
    }

    let right_slots: AnyElement = if entry.components.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_end()
            .pr(px(4.0))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(HexColor(0x000D_121E).with_alpha(0.55))
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child("Direct / Quest"),
            )
            .into_any_element()
    } else {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .child(row_top)
            .child(if entry.components.len() > 3 {
                row_bot.into_any_element()
            } else {
                div().into_any_element()
            })
            .into_any_element()
    };

    // Bottom Footer Strip (Mastery Laurel | Vaulted/Helminth | Owned / Ready / Crafting)
    let any_part_crafting = entry.crafting_completion_ms.or_else(|| {
        entry
            .components
            .iter()
            .filter_map(|c| c.crafting_completion_ms)
            .min()
    });

    let right_footer: AnyElement = if let Some(done_ms) = any_part_crafting {
        let done = (done_ms as u64 / 1_000) <= now_sec;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(ui_icon(
                if done {
                    IconName::CircleCheck
                } else {
                    IconName::Clock
                },
                13.0,
                if done {
                    theme.palette.success
                } else {
                    theme.palette.accent
                },
            ))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if done {
                        theme.palette.success.to_gpui_rgb()
                    } else {
                        theme.palette.accent.to_gpui_rgb()
                    })
                    .child(if done {
                        "Claimable".to_owned()
                    } else {
                        format_countdown(done_ms as u64, now_sec)
                    }),
            )
            .into_any_element()
    } else if entry.owned {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(ui_icon(IconName::CircleCheck, 13.0, theme.palette.success))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(HexColor(0x00E8_ECEF).to_gpui_rgb())
                    .child("Owned"),
            )
            .into_any_element()
    } else if matches!(
        entry.status,
        FoundryStatus::ReadyDirect | FoundryStatus::ReadyChain | FoundryStatus::Claimable
    ) {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(ui_icon(IconName::Sparkles, 13.0, theme.palette.success))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.success.to_gpui_rgb())
                    .child("Ready"),
            )
            .into_any_element()
    } else {
        div().w(px(48.0)).into_any_element()
    };

    let footer = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(7.0))
                .bg(HexColor(0x000A_0D14).with_alpha(0.36))
                .border_t_1()
                .border_color(HexColor(0x00FF_FFFF).with_alpha(0.06))
                // Left slot: Official Warframe Mastered Laurel Wreath (`IconMastered(xWhite).png` tinted gold)!
                .child(div().w(px(28.0)).flex().items_center().child(
                    if entry.mastered {
                        game_icon(
                            catalog,
                            "foundry_mastered",
                            IconName::Award,
                            18.0,
                            HexColor(0x00E5_C76B),
                        )
                    } else {
                        div().into_any_element()
                    },
                ))
                // Center slot: Official Warframe Prime Vault (`IconVault(xWhite).png`) & Helminth (`IconHelminth(xWhite).png`)!
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(if entry.vaulted {
                            game_icon(
                                catalog,
                                "foundry_vault",
                                IconName::Package,
                                16.0,
                                HexColor(0x00D8_DFEC),
                            )
                        } else if entry.resurgence {
                            game_icon(
                                catalog,
                                "foundry_resurgence",
                                IconName::Package,
                                16.0,
                                HexColor(0x00E5_C76B),
                            )
                        } else {
                            div().into_any_element()
                        })
                        .child(if entry.helminth_subsumed {
                            game_icon(
                                catalog,
                                "foundry_helminth",
                                IconName::Flame,
                                16.0,
                                HexColor(0x00E1_5A64),
                            )
                        } else {
                            div().into_any_element()
                        }),
                )
                // Right slot: Owned / Ready / Live Timer
                .child(right_footer);

    div()
        .id(format!("af-card-{idx}"))
        .cursor_pointer()
        .flex()
        .flex_col()
        .justify_between()
        .w_full()
        .h(px(178.0))
        .min_w_0()
        .rounded(px(10.0))
                    .bg(card_bg.to_gpui_rgb())
                    .border_1()
                    .border_color(card_border.to_gpui_rgb())
                    .hover(move |s| s.border_color(card_hover_border.to_gpui_rgb()))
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
                    // Card Header: Favorite Star + Item Name + Relic/Drops icon
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .px(px(11.0))
                            .pt(px(9.0))
                            .pb(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .id(format!("af-fav-{idx}"))
                                            .cursor_pointer()
                                            .flex_shrink_0()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if !this.view_states.foundry.favorites.remove(&fav_key)
                                                {
                                                    this.view_states
                                                        .foundry
                                                        .favorites
                                                        .insert(fav_key.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .child(ui_icon(
                                                if is_fav {
                                                    IconName::StarFill
                                                } else {
                                                    IconName::Star
                                                },
                                                13.0,
                                                if is_fav {
                                                    theme.palette.primary
                                                } else {
                                                    theme.palette.muted
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(HexColor(0x00F2_F4F8).to_gpui_rgb())
                                            .child(entry.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .opacity(0.70)
                                    .child(game_icon(
                                        catalog,
                                        "foundry_relic",
                                        IconName::Sparkles,
                                        15.0,
                                        theme.palette.muted,
                                    )),
                            ),
                    )
                    // Card Middle: Portrait left + 2×3 Component Slots right
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .child(portrait_box)
                            .child(right_slots),
                    )
                    // Card Footer
                    .child(footer)
                    .into_any_element()
}
