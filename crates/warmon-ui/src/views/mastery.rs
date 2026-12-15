//! WFHelper-style `Mastery` view:
//! Hero MR progression card with official Mastery emblem, XP bar, and per-category breakdown
//! mini-bars; interactive 5 sub-tabs; Grid/List view toggle; WFHelper Mastery Collection Card Grid
//! with 64×64 artwork, Mastered ribbon, Helminth badge, and bottom XP bar per card.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, div, img, px, uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::MasteryXpRecord;

use crate::components::{
    InspectorTarget, category_accent, compute_mastery_summary, empty_state,
    equipment_rank_from_affinity, format_compact, format_int, game_icon, is_6k_mastery_item,
    item_artwork, progress_bar, section_panel, status_pill, table_row_shell, ui_icon,
    virtual_scroll_viewport,
};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;
use crate::views::MasteryViewState;

const MASTERY_CATEGORIES: [Option<&str>; 6] = [
    None,
    Some("Warframe"),
    Some("Primary"),
    Some("Secondary"),
    Some("Melee"),
    Some("Companion"),
];

#[allow(clippy::too_many_arguments)]
pub fn render_mastery_view(
    inv: &Arc<InventoryState>,
    catalog: &Arc<CatalogState>,
    view_state: &mut MasteryViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let cache_key = (
        Arc::as_ptr(inv) as usize,
        Arc::as_ptr(&catalog.items) as usize,
    );
    if view_state.cache.key != cache_key || view_state.cache.summary.is_none() {
        let summary = compute_mastery_summary(inv, catalog);
        let xp_by_path: HashMap<&str, &MasteryXpRecord> = inv
            .mastery_xp
            .iter()
            .map(|m| (m.internal_path.as_str(), m))
            .collect();
        let mut all_entries: Vec<(warmon_domain::InternalPath, String, String, i64, bool, bool)> =
            Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cat_totals: HashMap<&'static str, (usize, usize)> = HashMap::new();

        for item in catalog.items.iter() {
            let is_masterable = matches!(
                item.category.as_str(),
                "Warframe"
                    | "Primary"
                    | "Secondary"
                    | "Melee"
                    | "Weapon"
                    | "Companion"
                    | "Archgun"
                    | "Archmelee"
            );
            if !is_masterable {
                continue;
            }
            let rec = xp_by_path.get(item.internal_path.as_str()).copied();
            let xp = rec.map_or(0, |r| r.xp);
            let mastered = rec.is_some_and(|r| r.mastered);
            let subsumed = rec.is_some_and(|r| r.helminth_subsumed);
            seen.insert(item.internal_path.as_str().to_owned());
            let bucket = match item.category.as_str() {
                "Warframe" => "Warframe",
                "Primary" | "Archgun" => "Primary",
                "Secondary" => "Secondary",
                "Melee" | "Archmelee" | "Weapon" => "Melee",
                _ => "Companion",
            };
            let entry = cat_totals.entry(bucket).or_insert((0, 0));
            entry.1 += 1;
            if mastered {
                entry.0 += 1;
            }
            all_entries.push((
                item.internal_path.clone(),
                item.name_en.clone(),
                item.category.clone(),
                xp,
                mastered,
                subsumed,
            ));
        }
        for rec in &inv.mastery_xp {
            if seen.contains(rec.internal_path.as_str()) {
                continue;
            }
            let cat = catalog
                .lookup_item(rec.internal_path.as_str())
                .map_or_else(|| "Equipment".to_owned(), |i| i.category.clone());
            all_entries.push((
                rec.internal_path.clone(),
                catalog.display_name_for(rec.internal_path.as_str()),
                cat,
                rec.xp,
                rec.mastered,
                rec.helminth_subsumed,
            ));
        }
        all_entries.sort_by(|a, b| {
            b.4.cmp(&a.4)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
        });
        view_state.cache.key = cache_key;
        view_state.cache.summary = Some(summary);
        view_state.cache.cat_totals = cat_totals;
        view_state.cache.entries = all_entries;
    }

    let summary = view_state
        .cache
        .summary
        .clone()
        .unwrap_or_else(|| compute_mastery_summary(inv, catalog));
    let mastered_count = summary.mastered_count;
    let subsumed_count = inv
        .mastery_xp
        .iter()
        .filter(|m| m.helminth_subsumed)
        .count();
    let est_mr = summary.rank;
    let total_xp = summary.total_mr_xp;
    let progress = summary.progress;
    let xp_needed = summary.xp_needed;
    let mr_label = summary.label;
    let cat_totals = &view_state.cache.cat_totals;
    let all_entries_len = view_state.cache.entries.len();

    // 1. WFHelper Compact Hero MR Progress Card + Category Breakdown Mini-Bars
    let mut cat_bars = div().flex().flex_row().flex_wrap().gap(px(10.0));
    for cat_name in ["Warframe", "Primary", "Secondary", "Melee", "Companion"] {
        let (done, total) = cat_totals.get(cat_name).copied().unwrap_or((0, 0));
        let frac = if total == 0 {
            0.0
        } else {
            done as f32 / total as f32
        };
        let col = category_accent(cat_name, theme);
        cat_bars = cat_bars.child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .flex_1()
                .min_w(px(120.0))
                .p(px(8.0))
                .rounded(px(7.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(cat_name),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(col.to_gpui_rgb())
                                .child(format!("{done}/{total}")),
                        ),
                )
                .child(progress_bar(frac, col, theme.palette.elevated, 4.0)),
        );
    }

    let hero_card = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(14.0))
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
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(46.0))
                                .rounded(px(10.0))
                                .bg(theme.bg_deep().to_gpui_rgb())
                                .border_1()
                                .border_color(theme.strong_border())
                                .child(game_icon(
                                    catalog,
                                    "nav_mastery",
                                    IconName::Award,
                                    30.0,
                                    theme.palette.primary,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_xl()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(theme.palette.primary.to_gpui_rgb())
                                                .child(mr_label),
                                        )
                                        .child(status_pill(
                                            format!("{} XP", format_compact(total_xp)),
                                            theme.palette.accent,
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.palette.muted.to_gpui_rgb())
                                        .child(format!(
                                            "{} XP to Rank {} ({:.1}%)",
                                            format_int(xp_needed),
                                            est_mr + 1,
                                            progress * 100.0
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(status_pill(
                            format!(
                                "{mastered_count} / {} Mastered",
                                all_entries_len.max(inv.mastery_xp.len())
                            ),
                            theme.semantic.badge_mastered,
                        ))
                        .child(status_pill(
                            format!("{subsumed_count} Helminth Subsumed"),
                            theme.palette.warning,
                        )),
                ),
        )
        .child(progress_bar(
            progress,
            theme.palette.primary,
            theme.bg_deep(),
            8.0,
        ))
        .child(cat_bars);

    // 2. Sub-tabs (WFHelper golden accent strip)
    let subtabs = [
        i18n.t(MsgKey::MasteryTabCollection),
        i18n.t(MsgKey::MasteryTabRoadmap),
        i18n.t(MsgKey::MasteryTabPlanned),
        i18n.t(MsgKey::MasteryTabCodex),
        i18n.t(MsgKey::MasteryTabIncarnon),
    ];
    let mut tab_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(4.0))
        .p(px(5.0))
        .rounded(px(10.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border());
    for (idx, lbl) in subtabs.iter().enumerate() {
        let active = view_state.active_tab == idx;
        tab_bar = tab_bar.child(
            div()
                .id(format!("mastery-tab-{idx}"))
                .cursor_pointer()
                .px(px(12.0))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.mastery.active_tab = idx;
                    cx.notify();
                }))
                .child((*lbl).to_owned()),
        );
    }

    // 3. Search + Grid/List Switch + Category filter toolbar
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
                .id("mastery-view-grid")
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
                    this.view_states.mastery.grid_mode = true;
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
                .id("mastery-view-list")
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
                    this.view_states.mastery.grid_mode = false;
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

    let mut filter_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(div().flex_1().min_w(px(220.0)).child(search_slot))
        .child(view_switch);

    for cat in MASTERY_CATEGORIES {
        let active = view_state.category_filter == cat;
        let lbl = cat.unwrap_or("All Types");
        filter_row = filter_row.child(
            div()
                .id(format!("mastery-cat-{lbl}"))
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(if active {
                    theme.palette.accent.with_alpha(0.18)
                } else {
                    theme.palette.surface.to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.palette.accent.with_alpha(0.55)
                } else {
                    theme.hairline_border()
                })
                .text_xs()
                .text_color(if active {
                    theme.palette.accent.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.mastery.category_filter = cat;
                    cx.notify();
                }))
                .child(lbl),
        );
    }
    let unmastered_only = view_state.unmastered_only;
    filter_row = filter_row.child(
        div()
            .id("mastery-unmastered-toggle")
            .cursor_pointer()
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(7.0))
            .bg(if unmastered_only {
                theme.palette.warning.with_alpha(0.18)
            } else {
                theme.palette.surface.to_hsla()
            })
            .border_1()
            .border_color(if unmastered_only {
                theme.palette.warning.with_alpha(0.55)
            } else {
                theme.hairline_border()
            })
            .text_xs()
            .text_color(if unmastered_only {
                theme.palette.warning.to_gpui_rgb()
            } else {
                theme.palette.foreground.to_gpui_rgb()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.view_states.mastery.unmastered_only =
                    !this.view_states.mastery.unmastered_only;
                cx.notify();
            }))
            .child("Unmastered Only"),
    );

    // Filter pre-sorted cached entries (zero catalog scan, zero sorting on scroll/hover!)
    let q = view_state.search_query.trim().to_ascii_lowercase();
    let filtered_indices: Vec<usize> = view_state
        .cache
        .entries
        .iter()
        .enumerate()
        .filter_map(|(i, (_, name, cat, _, mastered, _))| {
            if view_state.unmastered_only && *mastered {
                return None;
            }
            if let Some(cf) = view_state.category_filter
                && !cat.eq_ignore_ascii_case(cf)
            {
                return None;
            }
            if view_state.active_tab == 4 && !name.to_ascii_lowercase().contains("incarnon") {
                return None;
            }
            if !q.is_empty()
                && !name.to_ascii_lowercase().contains(&q)
                && !cat.to_ascii_lowercase().contains(&q)
            {
                return None;
            }
            Some(i)
        })
        .collect();

    let content_el: AnyElement = if filtered_indices.is_empty() {
        section_panel(
            theme,
            IconName::Award,
            format!("{} (0 items)", subtabs[view_state.active_tab]),
            None,
        )
        .child(empty_state(
            IconName::Award,
            "No Matching Equipment",
            "Adjust your category filter, search query, or sync your inventory.",
            theme,
        ))
        .into_any_element()
    } else if grid_mode {
        let cols = ((content_width_px / 184.0).floor() as u16)
            .clamp(2, 8)
            .min(filtered_indices.len().max(1) as u16);
        let cols_usize = usize::from(cols.max(1));
        let row_count = filtered_indices.len().div_ceil(cols_usize);
        let filtered_indices = Arc::new(filtered_indices);
        let catalog = Arc::clone(catalog);
        let sb_theme = theme.clone();
        let theme = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        let list = uniform_list(
            "mastery-virtual-grid",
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
                    let mut grid_row = div().w_full().grid().grid_cols(cols).gap(px(10.0));
                    for (col_offset, &entry_idx) in filtered_indices[start..end].iter().enumerate()
                    {
                        let Some((path, name, cat, xp, mastered, subsumed)) =
                            this.view_states.mastery.cache.entries.get(entry_idx)
                        else {
                            continue;
                        };
                        let idx = start + col_offset;
                        let path_str = path.as_str();
                        if catalog.local_icon_for(path_str).is_none() {
                            batch_icons.push(path_str.to_owned());
                        }
                        let max_xp = if cat == "Warframe" || cat == "Companion" {
                            900_000.0_f32
                        } else {
                            450_000.0_f32
                        };
                        let xp_frac = if *mastered {
                            1.0
                        } else {
                            (*xp as f32 / max_xp).clamp(0.0, 1.0)
                        };
                        let accent = category_accent(cat, &theme);
                        let inspect_path = path.clone();
                        let inspect_item = catalog.lookup_item(path_str).cloned();

                        let art_hero: AnyElement =
                            if let Some(local_path) = catalog.local_icon_for(path_str) {
                                img(local_path.clone())
                                    .size(px(64.0))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(44.0))
                                    .rounded(px(8.0))
                                    .bg(accent.with_alpha(0.14))
                                    .border_1()
                                    .border_color(accent.with_alpha(0.35))
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(accent.to_gpui_rgb())
                                    .child(WarMonImageCache::fallback_glyph(cat))
                                    .into_any_element()
                            };

                        grid_row = grid_row.child(
                            div()
                                .id(format!("mastery-card-{idx}"))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .justify_between()
                                .w_full()
                                .h(px(190.0))
                                .min_w_0()
                                .rounded(px(10.0))
                                .bg(theme.palette.surface.to_gpui_rgb())
                                .border_1()
                                .border_color(if *mastered {
                                    theme.semantic.badge_mastered.with_alpha(0.38)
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
                                            item: inspect_item.clone(),
                                        },
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(92.0))
                                        .w_full()
                                        .bg(theme.bg_deep().to_gpui_rgb())
                                        .border_b_1()
                                        .border_color(theme.hairline_border())
                                        .child(art_hero)
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(6.0))
                                                .left(px(6.0))
                                                .right(px(6.0))
                                                .flex()
                                                .flex_row()
                                                .justify_between()
                                                .items_center()
                                                .child(if *subsumed {
                                                    div()
                                                        .px(px(5.0))
                                                        .py(px(1.0))
                                                        .rounded(px(4.0))
                                                        .bg(theme.palette.warning.with_alpha(0.20))
                                                        .text_xs()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(
                                                            theme.palette.warning.to_gpui_rgb(),
                                                        )
                                                        .child("H")
                                                        .into_any_element()
                                                } else {
                                                    div().into_any_element()
                                                })
                                                .child(if *mastered {
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .size(px(20.0))
                                                        .rounded(px(999.0))
                                                        .bg(theme
                                                            .semantic
                                                            .badge_mastered
                                                            .with_alpha(0.22))
                                                        .border_1()
                                                        .border_color(
                                                            theme
                                                                .semantic
                                                                .badge_mastered
                                                                .with_alpha(0.55),
                                                        )
                                                        .child(ui_icon(
                                                            IconName::CircleCheck,
                                                            12.0,
                                                            theme.semantic.badge_mastered,
                                                        ))
                                                        .into_any_element()
                                                } else {
                                                    div().into_any_element()
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .p(px(9.0))
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .justify_between()
                                                .items_center()
                                                .text_xs()
                                                .child(
                                                    div()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(accent.to_gpui_rgb())
                                                        .child(cat.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(
                                                            theme.palette.muted.to_gpui_rgb(),
                                                        )
                                                        .child(if *mastered {
                                                            "Rank 30".to_owned()
                                                        } else {
                                                            let eq_rank =
                                                                equipment_rank_from_affinity(
                                                                    *xp,
                                                                    is_6k_mastery_item(
                                                                        path_str, cat,
                                                                    ),
                                                                );
                                                            format!("Rank {eq_rank}/30")
                                                        }),
                                                ),
                                        ),
                                )
                                .child(progress_bar(
                                    xp_frac,
                                    if *mastered {
                                        theme.semantic.badge_mastered
                                    } else {
                                        theme.palette.primary
                                    },
                                    theme.bg_deep(),
                                    4.0,
                                )),
                        );
                    }
                    rendered_rows.push(
                        div()
                            .w_full()
                            .pb(px(10.0))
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
    } else {
        let total = filtered_indices.len();
        let filtered_indices = Arc::new(filtered_indices);
        let catalog = Arc::clone(catalog);
        let theme_list = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        section_panel(
            theme,
            IconName::Award,
            format!(
                "{} ({} items)",
                subtabs[view_state.active_tab],
                format_int(total as i64)
            ),
            None,
        )
        .flex_1()
        .min_h_0()
        .child(virtual_scroll_viewport(
            uniform_list(
                "mastery-virtual-list",
                total,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let mut batch_icons = Vec::new();
                    let mut out = Vec::with_capacity(range.len());

                    for idx in range {
                        let Some(&entry_idx) = filtered_indices.get(idx) else {
                            continue;
                        };
                        let Some((path, name, cat, xp, mastered, subsumed)) =
                            this.view_states.mastery.cache.entries.get(entry_idx)
                        else {
                            continue;
                        };
                        let path_str = path.as_str();
                        if catalog.local_icon_for(path_str).is_none() {
                            batch_icons.push(path_str.to_owned());
                        }
                        let max_xp = if cat == "Warframe" || cat == "Companion" {
                            900_000.0_f32
                        } else {
                            450_000.0_f32
                        };
                        let xp_frac = if *mastered {
                            1.0
                        } else {
                            (*xp as f32 / max_xp).clamp(0.0, 1.0)
                        };
                        let inspect_path = path.clone();
                        let inspect_item = catalog.lookup_item(path_str).cloned();

                        out.push(
                            table_row_shell(idx, &theme_list)
                                .id(format!("mastery-row-{idx}"))
                                .h(px(52.0))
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
                                .child(item_artwork(&catalog, path_str, cat, 32.0, &theme_list))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(name.clone()),
                                                )
                                                .child(if *subsumed {
                                                    status_pill(
                                                        "Subsumed",
                                                        theme_list.palette.warning,
                                                    )
                                                } else {
                                                    div().into_any_element()
                                                }),
                                        )
                                        .child(div().w(px(160.0)).child(progress_bar(
                                            xp_frac,
                                            if *mastered {
                                                theme_list.semantic.badge_mastered
                                            } else {
                                                theme_list.palette.accent
                                            },
                                            theme_list.palette.elevated,
                                            4.0,
                                        ))),
                                )
                                .child(div().w(px(100.0)).child(status_pill(
                                    cat.clone(),
                                    category_accent(cat, &theme_list),
                                )))
                                .child(
                                    div()
                                        .w(px(90.0))
                                        .text_right()
                                        .text_xs()
                                        .text_color(theme_list.palette.muted.to_gpui_rgb())
                                        .child(if *xp > 0 {
                                            format!("{} XP", format_compact(*xp))
                                        } else {
                                            "0 XP".to_owned()
                                        }),
                                )
                                .child(div().w(px(104.0)).flex().justify_end().child(
                                    if *mastered {
                                        status_pill("Mastered", theme_list.semantic.badge_mastered)
                                    } else {
                                        status_pill("Unmastered", theme_list.palette.muted)
                                    },
                                ))
                                .into_any_element(),
                        );
                    }

                    if !batch_icons.is_empty() {
                        this.enqueue_missing_icons(batch_icons);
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

    let root = div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(hero_card)
        .child(tab_bar)
        .child(filter_row)
        .child(content_el)
        .into_any_element();

    (root, Vec::new())
}
