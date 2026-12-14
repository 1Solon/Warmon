//! 10-Widget `Dashboard` view (`M5.3`, `docs/spec/11-views-runs-dashboard-and-settings.md §2`):
//! WFHelper-style Orokin Dark Command Center with compact KPI tiles, rich planetary cycle cards,
//! active Void Fissures, Foundry build cards, Baro Ki'Teer, Market overview, and Run PBs.

use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, ConfigState, InventoryState, MarketState, RunsState, WorldState};
use warmon_domain::{InventorySource, compute_pt_sum_of_best};

use crate::components::{
    compute_mastery_summary, empty_state, format_compact, format_countdown, format_int, game_icon,
    item_artwork, kpi_card_with_icon, page_header_with_icon, progress_bar, relic_era_icon_key,
    section_panel, status_pill, ui_icon, world_cycle_icon_key,
};
use crate::platform_window::detect_presentation_tier;
use crate::theme::{HexColor, WarMonTheme};

/// Canonical 10 Dashboard widget identifiers (`workspaces.toml`).
pub const ALL_DASHBOARD_WIDGETS: [&str; 10] = [
    "world_cycles",
    "active_fissures",
    "baro_kiteer",
    "arbitrations",
    "foundry_ready",
    "inventory_value",
    "market_orders",
    "recent_trades",
    "mastery_progress",
    "run_pbs",
];

/// Clamp a popout window's `[x, y, w, h]` bounds cleanly inside a monitor work area.
pub fn clamp_popout_bounds(bounds: [i32; 4], monitor: [i32; 4]) -> [i32; 4] {
    let [mx, my, mw, mh] = monitor;
    let w = bounds[2].clamp(320, mw.max(320));
    let h = bounds[3].clamp(220, mh.max(220));
    let x = bounds[0].clamp(mx, (mx + mw - w).max(mx));
    let y = bounds[1].clamp(my, (my + mh - h).max(my));
    [x, y, w, h]
}

/// Honest pin tooltip reflecting actual compositor support (never lies on Wayland!).
pub fn popout_pin_tooltip() -> &'static str {
    let tier = detect_presentation_tier();
    if tier.supports_always_on_top_pin() {
        "Pin popout always-on-top"
    } else {
        "Wayland compositors manage always-on-top via your window manager (pin unavailable)"
    }
}

fn cycle_state_color(state: &str, theme: &WarMonTheme) -> HexColor {
    match state.to_ascii_lowercase().as_str() {
        "day" | "warm" | "fass" | "joy" => theme.palette.primary,
        "night" | "cold" | "vome" | "sorrow" => theme.palette.accent,
        "anger" | "fear" => theme.palette.danger,
        "envy" => theme.palette.success,
        _ => theme.palette.muted,
    }
}

fn fissure_tier_color(tier: &str, theme: &WarMonTheme) -> HexColor {
    match tier.to_ascii_lowercase().as_str() {
        "lith" => theme.semantic.rarity_common,
        "meso" => theme.semantic.rarity_uncommon,
        "neo" => theme.palette.accent,
        "axi" => theme.palette.primary,
        "requiem" => theme.palette.danger,
        "omnia" => theme.semantic.presence_ingame,
        _ => theme.palette.muted,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_dashboard_view(
    world: &WorldState,
    inv: &InventoryState,
    catalog: &CatalogState,
    market: &MarketState,
    runs: &RunsState,
    cfg: &ConfigState,
    now_sec: u64,
    theme: &WarMonTheme,
) -> AnyElement {
    let has_inventory =
        cfg.config.inventory_source != InventorySource::None || !inv.holdings.is_empty();
    let mastery = compute_mastery_summary(inv, catalog);
    let live_fissures: Vec<_> = world
        .snapshot
        .fissures
        .iter()
        .filter(|f| f.expiry_ms / 1_000 > now_sec)
        .collect();
    let ready_builds = inv
        .pending_recipes
        .iter()
        .filter(|p| (p.completion_at_ms as u64 / 1_000) <= now_sec)
        .count();

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_world",
            IconName::LayoutDashboard,
            22.0,
            theme.palette.primary,
        ),
        "Command Center",
        format!(
            "Workspace: {} · {} catalog items · {} relics indexed",
            cfg.workspaces.active().name,
            format_int(catalog.item_count as i64),
            format_int(catalog.relic_count as i64),
        ),
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    format!(
                        "Daily Reset {}",
                        format_countdown(world.snapshot.daily_reset_ms, now_sec)
                    ),
                    theme.palette.accent,
                ))
                .child(status_pill(
                    if catalog.syncing {
                        "Syncing Catalog…".to_owned()
                    } else {
                        "Live Feed Ready".to_owned()
                    },
                    if catalog.syncing {
                        theme.palette.warning
                    } else {
                        theme.palette.success
                    },
                ))
                .into_any_element(),
        ),
        theme,
    );

    // Top KPI Strip (4 responsive Orokin cards with official Warframe game icons).
    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(12.0))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "platinum",
                IconName::Coins,
                18.0,
                theme.semantic.currency_plat,
            ),
            "PLATINUM",
            if has_inventory {
                format!("{}p", format_int(inv.currencies.platinum))
            } else {
                "—".to_owned()
            },
            if has_inventory {
                format!(
                    "{} Ducats · {} Credits · {} Aya",
                    format_int(inv.currencies.ducats),
                    format_compact(inv.currencies.regular_credits),
                    format_int(inv.currencies.aya)
                )
            } else {
                "Connect Inventory to track wealth".to_owned()
            },
            theme.semantic.currency_plat,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "nav_inventory",
                IconName::Package,
                18.0,
                theme.palette.primary,
            ),
            "INVENTORY",
            if has_inventory {
                format_int(inv.holdings.len() as i64)
            } else {
                "Not Synced".to_owned()
            },
            if has_inventory {
                format!(
                    "{} Rivens · {} Endo",
                    inv.rivens.len(),
                    format_compact(inv.currencies.endo)
                )
            } else {
                "Enable Live Memory or AlecaFrame".to_owned()
            },
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "nav_mastery",
                IconName::Award,
                18.0,
                theme.semantic.badge_mastered,
            ),
            "MASTERY RANK",
            if has_inventory {
                mastery.label.clone()
            } else {
                "—".to_owned()
            },
            if has_inventory {
                format!(
                    "{} / {} mastered · {} MR XP",
                    mastery.mastered_count,
                    inv.mastery_xp.len(),
                    format_compact(mastery.total_mr_xp)
                )
            } else {
                "Awaiting inventory snapshot".to_owned()
            },
            theme.semantic.badge_mastered,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "relic_axi",
                IconName::Flame,
                18.0,
                theme.palette.success,
            ),
            "LIVE OPERATIONS",
            format!("{} Fissures", live_fissures.len()),
            format!(
                "{ready_builds} Foundry ready · {} crafting",
                inv.pending_recipes.len()
            ),
            theme.palette.success,
            theme,
        ));

    // Panel 1: Planetary & Duviri Cycles (WFHelper rich 5-card grid with obsidian icon wells).
    let mut cycles_grid = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .p(px(12.0));
    for cyc in &world.snapshot.cycles {
        let st_color = cycle_state_color(&cyc.state, theme);
        cycles_grid = cycles_grid.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(172.0))
                .rounded(px(9.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .hover(|s| {
                    s.bg(theme.palette.elevated.to_gpui_rgb())
                        .border_color(theme.strong_border())
                })
                .overflow_hidden()
                .child(div().h(px(2.0)).w_full().bg(st_color.with_alpha(0.85)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_between()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(30.0))
                                                .rounded(px(7.0))
                                                .bg(theme.palette.surface.to_gpui_rgb())
                                                .border_1()
                                                .border_color(theme.hairline_border())
                                                .child(game_icon(
                                                    catalog,
                                                    world_cycle_icon_key(&cyc.label),
                                                    IconName::Globe,
                                                    20.0,
                                                    st_color,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                                .child(cyc.label.clone()),
                                        ),
                                )
                                .child(status_pill(cyc.state.clone(), st_color)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_baseline()
                                .justify_between()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.palette.foreground.to_gpui_rgb())
                                        .child(format_countdown(cyc.expiry_ms, now_sec)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.palette.muted.to_gpui_rgb())
                                        .child(format!("→ {}", cyc.next_state)),
                                ),
                        ),
                ),
        );
    }
    let cycles_panel = section_panel(
        theme,
        IconName::Globe,
        "Planetary & Duviri Cycles",
        Some(status_pill(
            format!(
                "Weekly Reset: {}",
                format_countdown(world.snapshot.weekly_reset_ms, now_sec)
            ),
            theme.palette.muted,
        )),
    )
    .child(cycles_grid);

    // Panel 2: Active Void Fissures (WFHelper compact fissure mini-cards grid).
    let mut fissures_body = div().flex().flex_row().flex_wrap().gap(px(8.0)).p(px(12.0));
    if live_fissures.is_empty() {
        fissures_body = div().child(empty_state(
            IconName::Flame,
            "No Active Fissures Loaded",
            "Click Refresh in World State or check network connectivity.",
            theme,
        ));
    } else {
        for f in live_fissures.iter().take(8) {
            let t_col = fissure_tier_color(&f.tier, theme);
            let node_line = if f.faction.is_empty() {
                f.node.clone()
            } else {
                format!("{} · {}", f.node, f.faction)
            };
            fissures_body = fissures_body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_1()
                    .min_w(px(230.0))
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| {
                        s.bg(theme.palette.elevated.to_gpui_rgb())
                            .border_color(theme.strong_border())
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .flex_1()
                            .child(game_icon(
                                catalog,
                                relic_era_icon_key(&f.tier),
                                IconName::Sparkles,
                                22.0,
                                t_col,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(
                                                        theme.palette.foreground.to_gpui_rgb(),
                                                    )
                                                    .child(f.mission_type.clone()),
                                            )
                                            .child(if f.steel_path {
                                                status_pill("SP", theme.semantic.presence_ingame)
                                            } else {
                                                div().into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(node_line),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .child(status_pill(f.tier.clone(), t_col))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.palette.accent.to_gpui_rgb())
                                    .child(format_countdown(f.expiry_ms, now_sec)),
                            ),
                    ),
            );
        }
    }
    let fissures_panel = section_panel(
        theme,
        IconName::Flame,
        "Active Void Fissures",
        Some(status_pill(
            format!("{} live", live_fissures.len()),
            theme.palette.primary,
        )),
    )
    .flex_1()
    .min_w(px(380.0))
    .child(fissures_body);

    // Panel 3: Foundry In-Progress + Baro Ki'Teer + Steel Path Honor.
    let mut foundry_body = div().flex().flex_col().gap(px(8.0)).p(px(12.0));
    if inv.pending_recipes.is_empty() {
        foundry_body = foundry_body.child(
            div()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No active Foundry builds in current snapshot."),
        );
    } else {
        let mut build_grid = div().flex().flex_row().flex_wrap().gap(px(8.0));
        for p in inv.pending_recipes.iter().take(6) {
            let ready = (p.completion_at_ms as u64 / 1_000) <= now_sec;
            let name = catalog.display_name_for(p.internal_path.as_str());
            build_grid = build_grid.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_1()
                    .min_w(px(236.0))
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(if ready {
                        theme.palette.success.with_alpha(0.40)
                    } else {
                        theme.hairline_border()
                    })
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(item_artwork(
                                catalog,
                                p.internal_path.as_str(),
                                "Blueprint",
                                32.0,
                                theme,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(name),
                            ),
                    )
                    .child(div().flex_shrink_0().child(if ready {
                        status_pill("Claimable", theme.palette.success)
                    } else {
                        status_pill(
                            format_countdown(p.completion_at_ms as u64, now_sec),
                            theme.palette.accent,
                        )
                    })),
            );
        }
        foundry_body = foundry_body.child(build_grid);
    }

    let baro_line = match &world.snapshot.baro {
        Some(b) if b.active => format!(
            "Active at {} ({} items) · departs in {}",
            b.location,
            b.inventory.len(),
            format_countdown(b.expiry_ms, now_sec)
        ),
        Some(b) => format!(
            "Arriving at {} in {}",
            b.location,
            format_countdown(b.activation_ms, now_sec)
        ),
        None => "Baro Ki'Teer schedule synced locally".to_owned(),
    };
    foundry_body = foundry_body.child(
        div()
            .mt(px(2.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.palette.primary.with_alpha(0.08))
            .border_1()
            .border_color(theme.strong_border())
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(game_icon(
                        catalog,
                        "ducats",
                        IconName::Sparkles,
                        15.0,
                        theme.palette.primary,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.palette.primary.to_gpui_rgb())
                            .child("Baro Ki'Teer & Steel Path Honors"),
                    ),
            )
            .child(div().text_xs().child(baro_line))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(format!(
                        "Teshin Honors: {} → Next: {}",
                        world.snapshot.steel_path_honor, world.snapshot.steel_path_next_honor
                    )),
            ),
    );

    let foundry_panel = section_panel(
        theme,
        IconName::Hammer,
        "Foundry & Void Trader",
        Some(status_pill(
            format!("{ready_builds} ready"),
            if ready_builds > 0 {
                theme.palette.success
            } else {
                theme.palette.muted
            },
        )),
    )
    .flex_1()
    .min_w(px(340.0))
    .child(foundry_body);

    // Panel 4: Market, Mastery & Runs Overview Strip.
    let sob = compute_pt_sum_of_best(&runs.pt_runs).map_or_else(
        || "No PT PB yet".to_owned(),
        |(ms, _)| format!("PT SoB {:.2}s", (ms as f64) / 1_000.0),
    );
    let mastery_ratio = if inv.mastery_xp.is_empty() {
        0.0
    } else {
        mastery.mastered_count as f32 / inv.mastery_xp.len() as f32
    };
    let bottom_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(12.0))
        .child(
            section_panel(
                theme,
                IconName::Store,
                "Warframe.Market & Mastery",
                Some(status_pill(
                    if market.authenticated {
                        "Connected"
                    } else {
                        "Signed Out"
                    },
                    if market.authenticated {
                        theme.palette.success
                    } else {
                        theme.palette.muted
                    },
                )),
            )
            .flex_1()
            .min_w(px(320.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(status_pill(
                                format!("{} Orders", market.my_orders.len()),
                                theme.palette.primary,
                            ))
                            .child(status_pill(
                                format!("{} Riven Contracts", market.my_riven_contracts.len()),
                                theme.semantic.presence_ingame,
                            ))
                            .child(status_pill(
                                format!("{} Trades", market.trades.len()),
                                theme.palette.accent,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.bg_deep().to_gpui_rgb())
                            .border_1()
                            .border_color(theme.hairline_border())
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .text_xs()
                                    .child("Tracked Mastery Completion")
                                    .child(
                                        div()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.semantic.badge_mastered.to_gpui_rgb())
                                            .child(format!("{:.0}%", mastery_ratio * 100.0)),
                                    ),
                            )
                            .child(progress_bar(
                                mastery_ratio,
                                theme.semantic.badge_mastered,
                                theme.palette.elevated,
                                6.0,
                            )),
                    ),
            ),
        )
        .child(
            section_panel(
                theme,
                IconName::Activity,
                "Arbitrations & Run Records",
                Some(status_pill(sob, theme.palette.accent)),
            )
            .flex_1()
            .min_w(px(320.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.bg_deep().to_gpui_rgb())
                            .border_1()
                            .border_color(theme.hairline_border())
                            .child(game_icon(
                                catalog,
                                "vitus",
                                IconName::Activity,
                                20.0,
                                theme.semantic.currency_vitus,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!(
                                                "{} Upcoming Arbi Nodes · {} Favorites",
                                                format_int(world.arbi_schedule.len() as i64),
                                                world.favorite_arbi_nodes.len()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(format!(
                                                "{} Mission Runs · {} Arbi Runs · {} Profit-Taker Runs",
                                                runs.mission_runs.len(),
                                                runs.arbi_runs.len(),
                                                runs.pt_runs.len()
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(ui_icon(IconName::Shield, 13.0, theme.palette.muted))
                            .child(popout_pin_tooltip()),
                    ),
            ),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .child(kpis)
        .child(cycles_panel)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(14.0))
                .child(fissures_panel)
                .child(foundry_panel),
        )
        .child(bottom_row)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popout_bounds_clamp_inside_monitor_work_area() {
        assert_eq!(
            clamp_popout_bounds([2500, 1400, 600, 400], [0, 0, 1920, 1080]),
            [1320, 680, 600, 400]
        );
        assert_eq!(
            clamp_popout_bounds([-500, -100, 100, 100], [0, 0, 1920, 1080]),
            [0, 0, 320, 220]
        );
    }
}
