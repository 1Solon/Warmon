//! `Mastery` view: MR progression hero bar, interactive 5 sub-tabs, category filter chips,
//! search bar, item artwork, XP progress bars, and click-to-inspect.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::MasteryXpRecord;

use crate::components::{
    InspectorTarget, category_accent, empty_state, format_compact, format_int, game_icon,
    item_artwork, kpi_card, kpi_card_with_icon, page_header_with_icon, progress_bar, section_panel,
    status_pill, table_row_shell, ui_icon,
};
use crate::i18n::{I18n, MsgKey};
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

fn mr_xp_threshold(rank: i32) -> i64 {
    let r = i64::from(rank.max(0));
    if r <= 30 {
        2_500 * r * r
    } else {
        2_250_000 + (r - 30) * 147_500
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_mastery_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    view_state: &MasteryViewState,
    search_slot: AnyElement,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let mastered_count = inv.mastery_xp.iter().filter(|m| m.mastered).count();
    let subsumed_count = inv
        .mastery_xp
        .iter()
        .filter(|m| m.helminth_subsumed)
        .count();
    let total_xp: i64 = inv.mastery_xp.iter().map(|m| m.xp).sum();
    let est_mr = if total_xp >= 2_250_000 {
        30 + ((total_xp - 2_250_000) / 147_500) as i32
    } else {
        ((total_xp as f64) / 2_500.0).sqrt().floor() as i32
    };
    let cur_floor = mr_xp_threshold(est_mr);
    let next_ceil = mr_xp_threshold(est_mr + 1);
    let span = (next_ceil - cur_floor).max(1);
    let progress = ((total_xp - cur_floor).max(0) as f32 / span as f32).clamp(0.0, 1.0);
    let xp_needed = (next_ceil - total_xp).max(0);

    let mr_label = if est_mr > 30 {
        format!("LR {}", est_mr - 30)
    } else {
        format!("MR {est_mr}")
    };

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_mastery",
            IconName::Award,
            22.0,
            theme.palette.primary,
        ),
        i18n.t(MsgKey::MasteryTitle),
        "Track Warframe, Weapon & Companion mastery progress, Helminth subsume state, and XP milestones",
        Some(status_pill(
            format!("{mr_label} · {} XP", format_compact(total_xp)),
            theme.palette.primary,
        )),
        theme,
    );

    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "nav_mastery",
                IconName::Award,
                18.0,
                theme.palette.primary,
            ),
            "MASTERY RANK",
            mr_label,
            format!("{} XP to next rank", format_int(xp_needed)),
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card(
            IconName::CircleCheck,
            "MASTERED",
            format_int(mastered_count as i64),
            format!("of {} tracked equipment", inv.mastery_xp.len()),
            theme.semantic.badge_mastered,
            theme,
        ))
        .child(kpi_card(
            IconName::Flame,
            "HELMINTH SUBSUMED",
            subsumed_count.to_string(),
            "Warframes subsumed",
            theme.palette.warning,
            theme,
        ))
        .child(kpi_card(
            IconName::Layers,
            "CATALOG ITEMS",
            format_int(catalog.item_count as i64),
            "DE Public Export indexed",
            theme.palette.accent,
            theme,
        ));

    // MR Progress Hero Bar
    let progress_card = div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.palette.border.to_gpui_rgb())
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Rank {} → Rank {} Progress", est_mr, est_mr + 1)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .child(format!(
                            "{} / {} XP ({:.1}%)",
                            format_int((total_xp - cur_floor).max(0)),
                            format_int(span),
                            progress * 100.0
                        )),
                ),
        )
        .child(progress_bar(
            progress,
            theme.palette.primary,
            theme.palette.elevated,
            8.0,
        ));

    // Sub-tabs
    let subtabs = [
        i18n.t(MsgKey::MasteryTabCollection),
        i18n.t(MsgKey::MasteryTabRoadmap),
        i18n.t(MsgKey::MasteryTabPlanned),
        i18n.t(MsgKey::MasteryTabCodex),
        i18n.t(MsgKey::MasteryTabIncarnon),
    ];
    let mut tab_bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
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
                    theme.palette.primary.with_alpha(0.18)
                } else {
                    theme.palette.surface.to_hsla()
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

    // Search + Category filter toolbar
    let mut filter_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(div().flex_1().min_w(px(220.0)).child(search_slot));
    for cat in MASTERY_CATEGORIES {
        let active = view_state.category_filter == cat;
        let lbl = cat.unwrap_or("All Types");
        filter_row = filter_row.child(
            div()
                .id(format!("mastery-cat-{lbl}"))
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(if active {
                    theme.palette.accent.with_alpha(0.18)
                } else {
                    theme.palette.elevated.to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.palette.accent.with_alpha(0.45)
                } else {
                    theme.palette.border.to_hsla()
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
            .rounded(px(6.0))
            .bg(if unmastered_only {
                theme.palette.warning.with_alpha(0.18)
            } else {
                theme.palette.elevated.to_hsla()
            })
            .border_1()
            .border_color(if unmastered_only {
                theme.palette.warning.with_alpha(0.45)
            } else {
                theme.palette.border.to_hsla()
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

    let xp_by_path: HashMap<&str, &MasteryXpRecord> = inv
        .mastery_xp
        .iter()
        .map(|m| (m.internal_path.as_str(), m))
        .collect();

    // Build unified list of mastery-eligible items (catalog equipment + any inventory XP entries).
    let q = view_state.search_query.trim().to_ascii_lowercase();
    let mut entries: Vec<(warmon_domain::InternalPath, String, String, i64, bool, bool)> =
        Vec::new();
    let mut seen = std::collections::HashSet::new();

    for item in &catalog.items {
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
        entries.push((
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
        entries.push((
            rec.internal_path.clone(),
            catalog.display_name_for(rec.internal_path.as_str()),
            cat,
            rec.xp,
            rec.mastered,
            rec.helminth_subsumed,
        ));
    }

    entries.retain(|(_, name, cat, _, mastered, _)| {
        if view_state.unmastered_only && *mastered {
            return false;
        }
        if let Some(cf) = view_state.category_filter
            && !cat.eq_ignore_ascii_case(cf)
        {
            return false;
        }
        if view_state.active_tab == 4 && !name.to_ascii_lowercase().contains("incarnon") {
            return false;
        }
        if !q.is_empty()
            && !name.to_ascii_lowercase().contains(&q)
            && !cat.to_ascii_lowercase().contains(&q)
        {
            return false;
        }
        true
    });

    // Sort: In-progress / mastered items or alphabetical depending on tab.
    entries.sort_by(|a, b| {
        b.4.cmp(&a.4)
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });

    let mut missing_icons = Vec::new();
    let mut panel = section_panel(
        theme,
        IconName::Award,
        format!(
            "{} ({} items)",
            subtabs[view_state.active_tab],
            format_int(entries.len() as i64)
        ),
        None,
    );

    if entries.is_empty() {
        panel = panel.child(empty_state(
            IconName::Award,
            "No Matching Equipment",
            "Adjust your category filter, search query, or sync your inventory.",
            theme,
        ));
    } else {
        let limit = view_state.visible_limit;
        for (idx, (path, name, cat, xp, mastered, subsumed)) in
            entries.iter().take(limit).enumerate()
        {
            let path_str = path.as_str();
            if catalog.local_icon_for(path_str).is_none() {
                missing_icons.push(path_str.to_owned());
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

            panel = panel.child(
                table_row_shell(idx, theme)
                    .id(format!("mastery-row-{idx}"))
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
                    .child(item_artwork(catalog, path_str, cat, 32.0, theme))
                    .child(
                        div()
                            .flex_1()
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
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .child(if *subsumed {
                                        status_pill("Subsumed", theme.palette.warning)
                                    } else {
                                        div().into_any_element()
                                    }),
                            )
                            .child(div().w(px(160.0)).child(progress_bar(
                                xp_frac,
                                if *mastered {
                                    theme.semantic.badge_mastered
                                } else {
                                    theme.palette.accent
                                },
                                theme.palette.elevated,
                                4.0,
                            ))),
                    )
                    .child(
                        div()
                            .w(px(100.0))
                            .child(status_pill(cat.clone(), category_accent(cat, theme))),
                    )
                    .child(
                        div()
                            .w(px(90.0))
                            .text_right()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(if *xp > 0 {
                                format!("{} XP", format_compact(*xp))
                            } else {
                                "0 XP".to_owned()
                            }),
                    )
                    .child(div().w(px(104.0)).flex().justify_end().child(if *mastered {
                        status_pill("Mastered", theme.semantic.badge_mastered)
                    } else {
                        status_pill("Unmastered", theme.palette.muted)
                    })),
            );
        }

        if entries.len() > limit {
            let rem = entries.len() - limit;
            panel = panel.child(
                div().flex().justify_center().p(px(12.0)).child(
                    div()
                        .id("mastery-show-more")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(14.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .border_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.visible_limit += 100;
                            cx.notify();
                        }))
                        .child(ui_icon(IconName::ChevronDown, 14.0, theme.palette.primary))
                        .child(format!("Show 100 More ({rem} remaining)")),
                ),
            );
        }
    }

    let root = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .child(kpis)
        .child(progress_card)
        .child(tab_bar)
        .child(filter_row)
        .child(panel)
        .into_any_element();

    (root, missing_icons)
}
