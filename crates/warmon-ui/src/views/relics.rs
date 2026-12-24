//! WFHelper-style `Relics` view (`M4.4`, `docs/spec/09-views-progression.md §4`):
//! Compact Relic Card Grid (with 34×34 Era Relic PNG, inline Rare/Gold drop preview, Plat EV &
//! Ducat EV chips, Owned badge, Vaulted/Varzia tags) + List View toggle, 1–4p order-statistic EV
//! simulator, and click-to-inspect 6-drop Relic drawer.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{NavEntry, RelicQuality, select_relic_planner_rows};

use crate::components::{
    InspectorTarget, currency_readout, empty_state_panel, filter_chip, format_int, game_icon,
    ghost_tab, header_stat, header_stats_row, icon_button, relic_era_icon_key,
    responsive_grid_columns, section_panel_with_icon, status_pill, subtle_tag, table_row_shell,
    toolbar_row, view_header, virtual_scroll_viewport,
};
use crate::nav::nav_icon;
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::RelicsViewState;

const RELIC_ERAS: [Option<&str>; 6] = [
    None,
    Some("Lith"),
    Some("Meso"),
    Some("Neo"),
    Some("Axi"),
    Some("Requiem"),
];

const RELIC_QUALITIES: [(RelicQuality, &str); 4] = [
    (RelicQuality::Intact, "Intact"),
    (RelicQuality::Exceptional, "Exceptional"),
    (RelicQuality::Flawless, "Flawless"),
    (RelicQuality::Radiant, "Radiant"),
];

fn era_color(era: &str, theme: &WarMonTheme) -> HexColor {
    match era.to_ascii_lowercase().as_str() {
        "lith" => theme.semantic.rarity_common,
        "meso" => theme.semantic.rarity_uncommon,
        "neo" => theme.palette.accent,
        "axi" => theme.palette.primary,
        "requiem" => theme.palette.danger,
        _ => theme.palette.muted,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_relics_view(
    inv: &Arc<InventoryState>,
    catalog: &Arc<CatalogState>,
    view_state: &mut RelicsViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let cache_key = (
        Arc::as_ptr(inv) as usize,
        Arc::as_ptr(&catalog.relics) as usize,
        view_state.quality,
        view_state.squad_size,
    );
    if view_state.cache.key != cache_key {
        let mut owned_counts = BTreeMap::new();
        let mut total_owned_relics = 0i64;
        for h in &inv.holdings {
            if h.category.eq_ignore_ascii_case("relic")
                || h.internal_path
                    .as_str()
                    .to_ascii_lowercase()
                    .contains("voidprojection")
            {
                total_owned_relics += h.quantity;
            }
            *owned_counts
                .entry(h.internal_path.as_str().to_owned())
                .or_insert(0) += h.quantity;
        }
        // Collect needed reward names/paths from Mastery Plan pins so Relics'
        // `Contains Needed Reward` filter automatically surfaces relics for pinned goals.
        let mut needed_keys: Vec<String> = Vec::new();
        if !inv.mastery_plan_pins.is_empty() {
            for pin_path in &inv.mastery_plan_pins {
                needed_keys.push(pin_path.clone());
                if let Some(item) = catalog.lookup_item(pin_path) {
                    needed_keys.push(item.name_en.clone());
                }
                if let Some(rec) = catalog
                    .recipes
                    .iter()
                    .find(|r| r.result_path.as_str() == pin_path)
                {
                    needed_keys.push(rec.recipe_path.as_str().to_owned());
                    for ing in &rec.ingredients {
                        let owned = owned_counts
                            .get(ing.ingredient_path.as_str())
                            .copied()
                            .unwrap_or(0);
                        if owned < ing.count {
                            needed_keys.push(ing.ingredient_path.as_str().to_owned());
                            needed_keys
                                .push(catalog.display_name_for(ing.ingredient_path.as_str()));
                        }
                    }
                }
            }
        }
        let all_rows = select_relic_planner_rows(
            &catalog.relics,
            &owned_counts,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &needed_keys,
            view_state.quality,
            view_state.squad_size,
        );
        let owned_types = all_rows.iter().filter(|r| r.owned_count > 0).count();
        view_state.cache.key = cache_key;
        view_state.cache.total_owned_relics = total_owned_relics;
        view_state.cache.owned_types = owned_types;
        view_state.cache.rows = all_rows;
    }

    let total_owned_relics = view_state.cache.total_owned_relics;
    let owned_types = view_state.cache.owned_types;
    let all_rows = &view_state.cache.rows;

    let relic_idx_by_name: Arc<HashMap<String, usize>> = Arc::new(
        catalog
            .relics
            .iter()
            .enumerate()
            .map(|(i, r)| (r.name_en.clone(), i))
            .collect(),
    );

    let q = view_state.search_query.trim().to_ascii_lowercase();
    let filtered_indices: Vec<usize> = all_rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            if !view_state
                .era_filter
                .is_none_or(|e| r.era.eq_ignore_ascii_case(e))
            {
                return None;
            }
            if view_state.owned_only && r.owned_count <= 0 {
                return None;
            }
            if view_state.hide_vaulted && r.vaulted {
                return None;
            }
            if !q.is_empty()
                && !r.relic_name.to_ascii_lowercase().contains(&q)
                && !r.era.to_ascii_lowercase().contains(&q)
                && !relic_idx_by_name
                    .get(r.relic_name.as_str())
                    .and_then(|&ri| catalog.relics.get(ri))
                    .is_some_and(|rel| {
                        rel.rewards
                            .iter()
                            .any(|rw| rw.reward_name.to_ascii_lowercase().contains(&q))
                    })
            {
                return None;
            }
            Some(i)
        })
        .collect();

    let quality_label = match view_state.quality {
        RelicQuality::Intact => "Intact",
        RelicQuality::Exceptional => "Exceptional",
        RelicQuality::Flawless => "Flawless",
        RelicQuality::Radiant => "Radiant",
    };

    let header = view_header(
        "Relics",
        Some(
            header_stats_row()
                .child(header_stat(
                    Some(game_icon(
                        catalog,
                        "relic_axi",
                        IconName::Sparkles,
                        28.0,
                        theme.palette.primary,
                    )),
                    "Owned",
                    format_int(total_owned_relics),
                    theme.palette.foreground,
                    theme,
                ))
                .child(header_stat(
                    None,
                    "Unique Types",
                    format_int(owned_types as i64),
                    theme.palette.foreground,
                    theme,
                ))
                .child(header_stat(
                    None,
                    "Simulation",
                    format!("{quality_label} · {}p", view_state.squad_size),
                    theme.palette.primary,
                    theme,
                ))
                .into_any_element(),
        ),
        theme,
    );

    // Primary Toolbar: Era ghost tabs + Search + Grid/List switch
    let mut era_tabs = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    for era in RELIC_ERAS {
        let active = view_state.era_filter == era;
        let lbl = era.unwrap_or("All Eras");
        let icon_opt = era.map(|era_name| {
            game_icon(
                catalog,
                relic_era_icon_key(era_name),
                IconName::Sparkles,
                16.0,
                era_color(era_name, theme),
            )
        });
        era_tabs = era_tabs.child(
            ghost_tab(format!("relic-era-{lbl}"), lbl, icon_opt, active, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.view_states.relics.era_filter = era;
                    cx.notify();
                }),
            ),
        );
    }

    let grid_mode = view_state.grid_mode;
    let view_switch = div()
        .flex()
        .flex_row()
        .flex_shrink_0()
        .rounded(theme.radius_md())
        .overflow_hidden()
        .border_1()
        .border_color(theme.palette.border.to_gpui_rgb())
        .child(
            icon_button(
                "relic-view-grid",
                IconName::LayoutGrid,
                14.0,
                34.0,
                if grid_mode {
                    theme.palette.primary
                } else {
                    theme.palette.muted
                },
                false,
                theme,
            )
            .rounded_none()
            .bg(if grid_mode {
                theme.palette.primary.with_alpha(0.16)
            } else {
                theme.bg_deep().to_hsla()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_states.relics.grid_mode = true;
                cx.notify();
            })),
        )
        .child(
            icon_button(
                "relic-view-list",
                IconName::LayoutList,
                14.0,
                34.0,
                if grid_mode {
                    theme.palette.muted
                } else {
                    theme.palette.primary
                },
                false,
                theme,
            )
            .rounded_none()
            .bg(if grid_mode {
                theme.bg_deep().to_hsla()
            } else {
                theme.palette.primary.with_alpha(0.16)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_states.relics.grid_mode = false;
                cx.notify();
            })),
        );

    let primary_toolbar = toolbar_row(
        era_tabs.into_any_element(),
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .flex_1()
                .min_w(px(240.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .max_w(px(280.0))
                        .child(search_slot),
                )
                .child(view_switch)
                .into_any_element(),
        ),
        theme,
    );

    // Secondary Simulation & Filter Strip: Refinement Quality + Squad Size + Owned/Vaulted toggles
    let mut qual_chips = div().flex().flex_row().flex_wrap().gap(px(4.0));
    for (qual, lbl) in RELIC_QUALITIES {
        let active = view_state.quality == qual;
        qual_chips = qual_chips.child(
            filter_chip(format!("relic-qual-{lbl}"), lbl, None, active, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.view_states.relics.quality = qual;
                    cx.notify();
                }),
            ),
        );
    }

    let mut squad_chips = div().flex().flex_row().gap(px(4.0));
    for sz in 1u8..=4 {
        let active = view_state.squad_size == sz;
        squad_chips = squad_chips.child(
            filter_chip(
                format!("relic-squad-{sz}"),
                format!("{sz}p"),
                None,
                active,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view_states.relics.squad_size = sz;
                cx.notify();
            })),
        );
    }

    let owned_only = view_state.owned_only;
    let hide_vaulted = view_state.hide_vaulted;
    let filter_strip = div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(qual_chips)
                .child(squad_chips),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    filter_chip("relic-owned-only", "Owned Only", None, owned_only, theme)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.relics.owned_only =
                                !this.view_states.relics.owned_only;
                            cx.notify();
                        })),
                )
                .child(
                    filter_chip(
                        "relic-hide-vaulted",
                        "Hide Vaulted",
                        None,
                        hide_vaulted,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.view_states.relics.hide_vaulted =
                            !this.view_states.relics.hide_vaulted;
                        cx.notify();
                    })),
                ),
        );

    let total_filtered = filtered_indices.len();
    let body_el: AnyElement = if filtered_indices.is_empty() {
        empty_state_panel(
            IconName::Sparkles,
            "No Matching Relics",
            "Try turning off Owned Only or clearing your search filter.",
            theme,
        )
    } else if grid_mode {
        let cols =
            responsive_grid_columns(content_width_px, 276.0, 5).min(total_filtered.max(1) as u16);
        let cols_usize = usize::from(cols.max(1));
        let row_count = total_filtered.div_ceil(cols_usize);
        let filtered_indices = Arc::new(filtered_indices);
        let catalog = Arc::clone(catalog);
        let sb_theme = theme.clone();
        let theme = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        let list = uniform_list(
            "relics-virtual-grid",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let mut rendered_rows = Vec::with_capacity(range.len());

                for row_idx in range {
                    let start = row_idx * cols_usize;
                    let end = (start + cols_usize).min(filtered_indices.len());
                    if start >= end {
                        continue;
                    }
                    let slice = &filtered_indices[start..end];
                    let row_cols = slice.len() as u16;
                    let mut grid_row = div().w_full().grid().grid_cols(row_cols).gap(px(8.0));
                    for (col_offset, &entry_idx) in slice.iter().enumerate() {
                        let Some(row) = this.view_states.relics.cache.rows.get(entry_idx) else {
                            continue;
                        };
                        let idx = start + col_offset;
                        let e_col = era_color(&row.era, &theme);
                        let ducats_display = row
                            .expected_ducats
                            .map_or_else(|| "—".to_owned(), |d| format!("{d:.1}d"));
                        let relic_ref = relic_idx_by_name
                            .get(row.relic_name.as_str())
                            .and_then(|&ri| catalog.relics.get(ri));
                        let rare_drop = relic_ref
                            .and_then(|rel| {
                                rel.rewards
                                    .iter()
                                    .find(|rw| rw.rarity.eq_ignore_ascii_case("rare"))
                            })
                            .map(|rw| rw.reward_name.clone());
                        let uncommon_names: Vec<String> = relic_ref.map_or_default(|rel| {
                            rel.rewards
                                .iter()
                                .filter(|rw| rw.rarity.eq_ignore_ascii_case("uncommon"))
                                .take(2)
                                .map(|rw| rw.reward_name.clone())
                                .collect()
                        });

                        let mut card = div()
                            .id(format!("relic-card-{idx}"))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .w_full()
                            .h(px(164.0))
                            .min_w_0()
                            .rounded(theme.radius_md())
                            .bg(theme.palette.surface.to_gpui_rgb())
                            .border_1()
                            .border_color(theme.hairline_border())
                            .hover(|s| {
                                s.bg(theme.palette.elevated.to_gpui_rgb())
                                    .border_color(theme.strong_border())
                            })
                            .overflow_hidden();

                        if let Some(relic_obj) = relic_ref.cloned() {
                            card = card.cursor_pointer().on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_inspector(
                                        InspectorTarget::RelicDetail {
                                            relic: relic_obj.clone(),
                                        },
                                        cx,
                                    );
                                },
                            ));
                        }

                        card = card
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .p(px(10.0))
                                    .bg(theme.bg_deep().to_gpui_rgb())
                                    .border_b_1()
                                    .border_color(theme.hairline_border())
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .flex_shrink_0()
                                                    .size(px(36.0))
                                                    .rounded(theme.radius_sm())
                                                    .bg(theme.palette.surface.to_gpui_rgb())
                                                    .border_1()
                                                    .border_color(e_col.with_alpha(0.35))
                                                    .child(game_icon(
                                                        &catalog,
                                                        relic_era_icon_key(&row.era),
                                                        IconName::Sparkles,
                                                        26.0,
                                                        e_col,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .items_start()
                                                    .gap(px(2.0))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_sm()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(
                                                                theme
                                                                    .palette
                                                                    .foreground
                                                                    .to_gpui_rgb(),
                                                            )
                                                            .child(row.relic_name.clone()),
                                                    )
                                                    .child(if row.resurgence_varzia {
                                                        subtle_tag(
                                                            "Varzia",
                                                            theme.palette.accent,
                                                            None,
                                                        )
                                                    } else if row.vaulted {
                                                        subtle_tag(
                                                            "Vaulted",
                                                            theme.semantic.badge_vaulted,
                                                            None,
                                                        )
                                                    } else {
                                                        subtle_tag(
                                                            "Active",
                                                            theme.palette.success,
                                                            None,
                                                        )
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(7.0))
                                            .py(px(3.0))
                                            .rounded(theme.radius_xs())
                                            .bg(theme.palette.surface.to_gpui_rgb())
                                            .border_1()
                                            .border_color(if row.owned_count > 0 {
                                                theme.strong_border()
                                            } else {
                                                theme.hairline_border()
                                            })
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(if row.owned_count > 0 {
                                                theme.palette.primary.to_gpui_rgb()
                                            } else {
                                                theme.palette.muted.to_gpui_rgb()
                                            })
                                            .child(format!("×{}", row.owned_count)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .p(px(10.0))
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .size(px(6.0))
                                                    .rounded(theme.radius_pip())
                                                    .bg(theme.semantic.rarity_rare.to_gpui_rgb()),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(
                                                        theme.semantic.rarity_rare.to_gpui_rgb(),
                                                    )
                                                    .child(rare_drop.unwrap_or_else(|| {
                                                        "Inspect drop table".to_owned()
                                                    })),
                                            ),
                                    )
                                    .child(if uncommon_names.is_empty() {
                                        div().into_any_element()
                                    } else {
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(uncommon_names.join(" · "))
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .bg(theme.bg_deep().with_alpha(0.55))
                                    .border_t_1()
                                    .border_color(theme.hairline_border())
                                    .child(currency_readout(
                                        &catalog,
                                        "platinum",
                                        IconName::Coins,
                                        format!("{:.1}p EV", row.expected_plat),
                                        theme.semantic.currency_plat,
                                        theme.semantic.currency_plat,
                                        13.0,
                                    ))
                                    .child(currency_readout(
                                        &catalog,
                                        "ducats",
                                        IconName::Sparkles,
                                        ducats_display,
                                        theme.semantic.currency_ducats,
                                        theme.semantic.currency_ducats,
                                        13.0,
                                    )),
                            );

                        grid_row = grid_row.child(card);
                    }
                    rendered_rows.push(
                        div()
                            .w_full()
                            .pb(px(8.0))
                            .child(grid_row)
                            .into_any_element(),
                    );
                }

                rendered_rows
            }),
        );
        virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
    } else {
        let filtered_indices = Arc::new(filtered_indices);
        let catalog = Arc::clone(catalog);
        let theme_list = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        section_panel_with_icon(
            theme,
            nav_icon(&catalog, NavEntry::Relics, 16.0, theme.palette.primary),
            format!("Relics ({total_filtered} matching)"),
            Some(status_pill(
                "Click any relic to inspect drops",
                theme.palette.muted,
            )),
        )
        .flex_1()
        .min_h_0()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .py(px(7.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_b_1()
                .border_color(theme.hairline_border())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(div().w(px(96.0)).child("ERA"))
                .child(div().flex_1().child("RELIC"))
                .child(div().w(px(74.0)).text_right().child("OWNED"))
                .child(div().w(px(90.0)).text_right().child("PLAT EV"))
                .child(div().w(px(96.0)).text_right().child("DUCAT EV"))
                .child(div().w(px(120.0)).text_right().child("STATUS")),
        )
        .child(virtual_scroll_viewport(
            uniform_list(
                "relics-virtual-list",
                total_filtered,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let mut out = Vec::with_capacity(range.len());
                    for idx in range {
                        let Some(&entry_idx) = filtered_indices.get(idx) else {
                            continue;
                        };
                        let Some(row) = this.view_states.relics.cache.rows.get(entry_idx) else {
                            continue;
                        };
                        let e_col = era_color(&row.era, &theme_list);
                        let ducats_display = row
                            .expected_ducats
                            .map_or_else(|| "—".to_owned(), |d| format!("{d:.1}d"));
                        let relic_match = relic_idx_by_name
                            .get(row.relic_name.as_str())
                            .and_then(|&ri| catalog.relics.get(ri))
                            .cloned();

                        let mut row_el = table_row_shell(idx, &theme_list)
                            .id(format!("relic-row-{idx}"))
                            .h(px(46.0));
                        if let Some(relic_obj) = relic_match {
                            row_el = row_el.cursor_pointer().on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_inspector(
                                        InspectorTarget::RelicDetail {
                                            relic: relic_obj.clone(),
                                        },
                                        cx,
                                    );
                                },
                            ));
                        }

                        out.push(
                            row_el
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(game_icon(
                                            &catalog,
                                            relic_era_icon_key(&row.era),
                                            IconName::Sparkles,
                                            22.0,
                                            e_col,
                                        ))
                                        .child(status_pill(row.era.clone(), e_col)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .truncate()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(row.relic_name.clone()),
                                )
                                .child(
                                    div()
                                        .w(px(74.0))
                                        .text_right()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(if row.owned_count > 0 {
                                            theme_list.palette.foreground.to_gpui_rgb()
                                        } else {
                                            theme_list.palette.muted.to_gpui_rgb()
                                        })
                                        .child(format!("×{}", row.owned_count)),
                                )
                                .child(
                                    div()
                                        .w(px(90.0))
                                        .text_right()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme_list.semantic.currency_plat.to_gpui_rgb())
                                        .child(format!("{:.1}p", row.expected_plat)),
                                )
                                .child(
                                    div()
                                        .w(px(96.0))
                                        .text_right()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(
                                            theme_list.semantic.currency_ducats.to_gpui_rgb(),
                                        )
                                        .child(ducats_display),
                                )
                                .child(
                                    div()
                                        .w(px(120.0))
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .gap(px(4.0))
                                        .child(if row.resurgence_varzia {
                                            status_pill("Varzia", theme_list.palette.accent)
                                        } else if row.vaulted {
                                            status_pill(
                                                "Vaulted",
                                                theme_list.semantic.badge_vaulted,
                                            )
                                        } else {
                                            status_pill("Active", theme_list.palette.success)
                                        }),
                                )
                                .into_any_element(),
                        );
                    }
                    out
                }),
            ),
            &scroll_handle,
            theme,
            false,
        ))
        .into_any_element()
    };

    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(header)
        .child(primary_toolbar)
        .child(filter_strip)
        .child(body_el)
        .into_any_element()
}
