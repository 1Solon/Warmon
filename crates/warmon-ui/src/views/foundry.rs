//! `Foundry` view: live 1s build countdowns, real catalog names & item artwork, depth-4
//! `Ready (Chain)` buildability, interactive search/filters, and click-to-inspect ingredients.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, ConfigState, InventoryState};
use warmon_domain::{FoundryStatus, evaluate_foundry_buildability};

use crate::components::{
    InspectorTarget, empty_state, format_countdown, format_duration_sec, format_int, game_icon,
    item_artwork, kpi_card, page_header_with_icon, section_panel, status_pill, table_row_shell,
    ui_icon,
};
use crate::i18n::{I18n, MsgKey};
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;
use crate::views::FoundryViewState;

#[allow(clippy::too_many_arguments)]
pub fn render_foundry_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    cfg: &ConfigState,
    view_state: &FoundryViewState,
    search_slot: AnyElement,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let mut pool = BTreeMap::new();
    for h in &inv.holdings {
        *pool.entry(h.internal_path.clone()).or_insert(0i64) += h.quantity;
    }
    let recipes_by_result: BTreeMap<_, _> = catalog
        .recipes
        .iter()
        .map(|r| (r.result_path.clone(), r.clone()))
        .collect();

    let claimable_count = inv
        .pending_recipes
        .iter()
        .filter(|p| (p.completion_at_ms as u64 / 1_000) <= now_sec)
        .count();
    let crafting_count = inv.pending_recipes.len().saturating_sub(claimable_count);

    let q = view_state.search_query.trim().to_ascii_lowercase();
    let mut ready_bp_count = 0usize;
    let mut filtered_recipes = Vec::new();
    for rec in &catalog.recipes {
        let status = evaluate_foundry_buildability(rec, &recipes_by_result, &pool, false, false);
        let is_ready = matches!(
            status,
            FoundryStatus::ReadyDirect | FoundryStatus::ReadyChain | FoundryStatus::Claimable
        );
        if is_ready {
            ready_bp_count += 1;
        }
        if view_state.ready_only && !is_ready {
            continue;
        }
        let name = catalog.display_name_for(rec.result_path.as_str());
        if !q.is_empty()
            && !name.to_ascii_lowercase().contains(&q)
            && !rec.result_path.as_str().to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        filtered_recipes.push((rec, name, status));
    }

    // Prioritize ready blueprints first, then alphabetical.
    filtered_recipes.sort_by(|a, b| {
        let rank = |s: FoundryStatus| match s {
            FoundryStatus::Claimable => 0,
            FoundryStatus::ReadyDirect => 1,
            FoundryStatus::ReadyChain => 2,
            FoundryStatus::InProgress => 3,
            FoundryStatus::NotReady => 4,
        };
        rank(a.2)
            .cmp(&rank(b.2))
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_foundry",
            IconName::Hammer,
            22.0,
            theme.palette.primary,
        ),
        "Foundry",
        "Track active crafting timers, depth-4 component chains, and blueprint ingredients",
        None,
        theme,
    );

    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card(
            IconName::CircleCheck,
            "CLAIMABLE",
            claimable_count.to_string(),
            "Ready to claim in-game",
            theme.palette.success,
            theme,
        ))
        .child(kpi_card(
            IconName::Clock,
            "CRAFTING NOW",
            crafting_count.to_string(),
            "Active Foundry slots",
            theme.palette.accent,
            theme,
        ))
        .child(kpi_card(
            IconName::Sparkles,
            "CRAFTABLE BLUEPRINTS",
            ready_bp_count.to_string(),
            "Direct or component chain ready",
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card(
            IconName::Layers,
            "INDEXED RECIPES",
            format_int(catalog.recipes.len() as i64),
            "DE Public Export recipes",
            theme.palette.muted,
            theme,
        ));

    let mut missing_icons = Vec::new();

    // Active In-Progress Builds Panel
    let hide_claimable = cfg.config.hide_claimable;
    let hide_btn = div()
        .id("foundry-toggle-hide-claimable")
        .cursor_pointer()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(if hide_claimable {
            theme.palette.primary.with_alpha(0.18)
        } else {
            theme.palette.elevated.to_hsla()
        })
        .border_1()
        .border_color(if hide_claimable {
            theme.palette.primary.with_alpha(0.45)
        } else {
            theme.palette.border.to_hsla()
        })
        .text_xs()
        .text_color(if hide_claimable {
            theme.palette.primary.to_gpui_rgb()
        } else {
            theme.palette.foreground.to_gpui_rgb()
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.update_config_field(|c| c.hide_claimable = !c.hide_claimable, cx);
        }))
        .child(if hide_claimable {
            "Showing Crafting Only"
        } else {
            "Hide Claimable"
        })
        .into_any_element();

    let mut in_progress_panel = section_panel(
        theme,
        IconName::Clock,
        format!("In Progress Builds ({})", inv.pending_recipes.len()),
        Some(hide_btn),
    );

    if inv.pending_recipes.is_empty() {
        in_progress_panel = in_progress_panel.child(empty_state(
            IconName::Hammer,
            "No Active Builds",
            "Start crafting in Warframe and sync your inventory to track timers here.",
            theme,
        ));
    } else {
        for (idx, p) in inv.pending_recipes.iter().enumerate() {
            let ready = (p.completion_at_ms as u64 / 1_000) <= now_sec;
            if ready && hide_claimable {
                continue;
            }
            let path_str = p.internal_path.as_str();
            if catalog.local_icon_for(path_str).is_none() {
                missing_icons.push(path_str.to_owned());
            }
            let name = catalog.display_name_for(path_str);
            let inspect_path = p.internal_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();

            in_progress_panel = in_progress_panel.child(
                table_row_shell(idx, theme)
                    .id(format!("foundry-pending-{idx}"))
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
                    .child(item_artwork(catalog, path_str, "Blueprint", 30.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(if ready {
                        status_pill(i18n.t(MsgKey::FoundryClaimable), theme.palette.success)
                    } else {
                        status_pill(
                            format_countdown(p.completion_at_ms as u64, now_sec),
                            theme.palette.accent,
                        )
                    }),
            );
        }
    }

    // Blueprints Search & Filter Bar
    let ready_only = view_state.ready_only;
    let bp_toolbar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(div().flex_1().min_w(px(240.0)).child(search_slot))
        .child(
            div()
                .id("foundry-ready-only")
                .cursor_pointer()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(if ready_only {
                    theme.palette.success.with_alpha(0.18)
                } else {
                    theme.palette.elevated.to_hsla()
                })
                .border_1()
                .border_color(if ready_only {
                    theme.palette.success.with_alpha(0.45)
                } else {
                    theme.palette.border.to_hsla()
                })
                .text_xs()
                .font_weight(if ready_only {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if ready_only {
                    theme.palette.success.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_states.foundry.ready_only = !this.view_states.foundry.ready_only;
                    cx.notify();
                }))
                .child(format!("Ready to Build Only ({ready_bp_count})")),
        );

    let mut bp_panel = section_panel(
        theme,
        IconName::Layers,
        format!("Blueprint Catalog ({} matching)", filtered_recipes.len()),
        Some(status_pill(
            "Click row for ingredients",
            theme.palette.muted,
        )),
    );

    if filtered_recipes.is_empty() {
        bp_panel = bp_panel.child(empty_state(
            IconName::Layers,
            "No Matching Blueprints",
            "Sync Catalog or adjust your search/filter.",
            theme,
        ));
    } else {
        let limit = view_state.visible_limit;
        for (idx, (rec, name, status)) in filtered_recipes.iter().take(limit).enumerate() {
            let path_str = rec.result_path.as_str();
            if catalog.local_icon_for(path_str).is_none() {
                missing_icons.push(path_str.to_owned());
            }
            let (lbl, color) = match status {
                FoundryStatus::Claimable => {
                    (i18n.t(MsgKey::FoundryClaimable), theme.palette.success)
                }
                FoundryStatus::InProgress => {
                    (i18n.t(MsgKey::FoundryInProgress), theme.palette.accent)
                }
                FoundryStatus::ReadyDirect => {
                    (i18n.t(MsgKey::FoundryReadyDirect), theme.palette.success)
                }
                FoundryStatus::ReadyChain => {
                    (i18n.t(MsgKey::FoundryReadyChain), theme.palette.primary)
                }
                FoundryStatus::NotReady => ("Not Ready", theme.palette.muted),
            };
            let inspect_path = rec.result_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();
            let build_meta = format!(
                "{} ingredients · {} · {} cr",
                rec.ingredients.len(),
                rec.build_time_sec
                    .map_or_else(|| "—".to_owned(), format_duration_sec),
                format_int(rec.build_price.unwrap_or(0))
            );

            bp_panel = bp_panel.child(
                table_row_shell(idx, theme)
                    .id(format!("foundry-bp-{idx}"))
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
                    .child(item_artwork(catalog, path_str, "Blueprint", 30.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(build_meta),
                            ),
                    )
                    .child(status_pill(lbl, color)),
            );
        }

        if filtered_recipes.len() > limit {
            let rem = filtered_recipes.len() - limit;
            bp_panel = bp_panel.child(
                div().flex().justify_center().p(px(12.0)).child(
                    div()
                        .id("foundry-show-more")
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
                            this.view_states.foundry.visible_limit += 80;
                            cx.notify();
                        }))
                        .child(ui_icon(IconName::ChevronDown, 14.0, theme.palette.primary))
                        .child(format!("Show 80 More ({rem} remaining)")),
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
        .child(in_progress_panel)
        .child(bp_toolbar)
        .child(bp_panel)
        .into_any_element();

    (root, missing_icons)
}
