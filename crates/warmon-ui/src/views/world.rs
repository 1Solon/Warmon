//! WFHelper-style `World` 4-tab view (`World` planetary cycle cards, high-density Void Fissure
//! cards, dual-side Invasions, `Arbis` schedule with favorite toggles, `Dailies` interactive UTC
//! checklist with progress bars, and `Baro` card grid + local visit planner).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{AppCommand, CatalogState, WorldState};

use crate::components::{
    empty_state, format_countdown, format_int, game_icon, kpi_card, progress_bar,
    relic_era_icon_key, section_panel, status_pill, table_row_shell, ui_icon, world_cycle_icon_key,
};
use crate::i18n::{I18n, MsgKey};
use crate::router::WorldTab;
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::WorldViewState;

const DAILY_TASKS: &[(&str, &str)] = &[
    ("daily:sortie", "Sortie"),
    ("daily:syndicate_cap", "Syndicate Daily Standing Cap"),
    ("daily:focus_cap", "Focus Daily Cap"),
    ("daily:sp_incursions", "Steel Path Incursions (0/5)"),
    ("daily:simaris", "Cephalon Simaris Target"),
    ("daily:login_tribute", "Daily Tribute"),
];

const WEEKLY_TASKS: &[(&str, &str)] = &[
    ("weekly:archon_hunt", "Archon Hunt"),
    ("weekly:netracells", "Netracells (0/5)"),
    ("weekly:archimedea", "Deep / Temporal Archimedea"),
    ("weekly:kahl", "Kahl's Garrison"),
    ("weekly:maroo", "Maroo's Ayatan Hunt"),
    ("weekly:clem", "Help Clem"),
    ("weekly:sp_honors", "Teshin Steel Path Honors"),
    ("weekly:iron_wake", "Iron Wake (Palladino)"),
    ("weekly:bird3_shard", "Bird 3 Archon Shard"),
    ("weekly:circuit_normal", "The Circuit (Normal)"),
    ("weekly:circuit_sp", "The Circuit (Steel Path)"),
    ("weekly:calendar_1999", "1999 Calendar"),
];

const FISSURE_ERAS: [Option<&str>; 7] = [
    None,
    Some("Lith"),
    Some("Meso"),
    Some("Neo"),
    Some("Axi"),
    Some("Requiem"),
    Some("Omnia"),
];

fn cycle_color(state: &str, theme: &WarMonTheme) -> HexColor {
    match state.to_ascii_lowercase().as_str() {
        "day" | "warm" | "fass" | "joy" => theme.palette.primary,
        "night" | "cold" | "vome" | "sorrow" => theme.palette.accent,
        "anger" | "fear" => theme.palette.danger,
        "envy" => theme.palette.success,
        _ => theme.palette.muted,
    }
}

fn cycle_icon(state: &str) -> IconName {
    match state.to_ascii_lowercase().as_str() {
        "day" | "warm" | "fass" | "joy" => IconName::Sun,
        "night" | "cold" | "vome" | "sorrow" => IconName::Moon,
        _ => IconName::Compass,
    }
}

fn tier_color(tier: &str, theme: &WarMonTheme) -> HexColor {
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
pub fn render_world_view(
    tab: WorldTab,
    state: &WorldState,
    catalog: &CatalogState,
    view_state: &WorldViewState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    match tab {
        WorldTab::World => {
            render_world_sections(state, catalog, view_state, now_sec, theme, i18n, cx)
        }
        WorldTab::Arbis => render_arbis_tab(state, view_state, now_sec, theme, cx),
        WorldTab::Dailies => render_dailies_tab(state, now_sec, theme, cx),
        WorldTab::Baro => render_baro_tab(state, catalog, now_sec, theme, i18n),
    }
}

fn render_world_sections(
    state: &WorldState,
    catalog: &CatalogState,
    view_state: &WorldViewState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let snap = &state.snapshot;

    // 1. WFHelper Planetary Cycles Cards (36×36 official planet icon well + countdown + state pill)
    let mut cycles_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .p(px(12.0));
    for c in &snap.cycles {
        let col = cycle_color(&c.state, theme);
        cycles_row = cycles_row.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(184.0))
                .rounded(px(9.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .hover(|s| {
                    s.bg(theme.palette.elevated.to_gpui_rgb())
                        .border_color(theme.strong_border())
                })
                .overflow_hidden()
                .child(div().h(px(2.0)).w_full().bg(col.with_alpha(0.85)))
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
                                .justify_between()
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
                                                .size(px(36.0))
                                                .rounded(px(8.0))
                                                .bg(theme.palette.surface.to_gpui_rgb())
                                                .border_1()
                                                .border_color(theme.hairline_border())
                                                .child(game_icon(
                                                    catalog,
                                                    world_cycle_icon_key(&c.label),
                                                    cycle_icon(&c.state),
                                                    26.0,
                                                    col,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.0))
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(
                                                            theme.palette.foreground.to_gpui_rgb(),
                                                        )
                                                        .child(c.label.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(
                                                            theme.palette.muted.to_gpui_rgb(),
                                                        )
                                                        .child(format!("Next: {}", c.next_state)),
                                                ),
                                        ),
                                )
                                .child(status_pill(c.state.clone(), col)),
                        )
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(format_countdown(c.expiry_ms, now_sec)),
                        ),
                ),
        );
    }

    // 2. Reset timers strip + Steel Path Honor
    let resets_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card(
            IconName::Clock,
            "DAILY RESET (00:00 UTC)",
            format_countdown(snap.daily_reset_ms, now_sec),
            "Sortie · Focus · Syndicate Caps",
            theme.palette.accent,
            theme,
        ))
        .child(kpi_card(
            IconName::Clock,
            "WEEKLY RESET (MON UTC)",
            format_countdown(snap.weekly_reset_ms, now_sec),
            "Archon · Netracells · Circuit",
            theme.semantic.presence_ingame,
            theme,
        ))
        .child(kpi_card(
            IconName::Swords,
            "CODA / TENET ROTATION",
            format_countdown(snap.coda_tenet_reset_ms, now_sec),
            "Ergo Glast & Eleanor 4-day cycle",
            theme.palette.warning,
            theme,
        ))
        .child(kpi_card(
            IconName::Shield,
            "STEEL PATH HONORS",
            snap.steel_path_honor.clone(),
            format!("Next: {}", snap.steel_path_next_honor),
            theme.palette.primary,
            theme,
        ));

    // 3. Void Fissures interactive filter bar + WFHelper Fissure Cards Grid
    let mut filter_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(10.0))
        .bg(theme.bg_deep().with_alpha(0.45))
        .border_b_1()
        .border_color(theme.hairline_border());

    let mut era_chips = div().flex().flex_row().flex_wrap().gap(px(6.0));
    for era in FISSURE_ERAS {
        let active = view_state.fissure_era == era;
        let label = era.unwrap_or("All Eras");
        era_chips = era_chips.child(
            div()
                .id(format!("world-fissure-era-{label}"))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(if active {
                    theme.palette.primary.with_alpha(0.18)
                } else {
                    theme.bg_deep().to_hsla()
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.world.fissure_era = era;
                    cx.notify();
                }))
                .child(if let Some(era_name) = era {
                    game_icon(
                        catalog,
                        relic_era_icon_key(era_name),
                        IconName::Sparkles,
                        14.0,
                        tier_color(era_name, theme),
                    )
                } else {
                    div().into_any_element()
                })
                .child(label),
        );
    }

    let mut mode_chips = div().flex().flex_row().gap(px(6.0));
    for (mode_id, mode_lbl) in [(0u8, "All Modes"), (1, "Normal"), (2, "Steel Path")] {
        let active = view_state.fissure_mode == mode_id;
        mode_chips = mode_chips.child(
            div()
                .id(format!("world-fissure-mode-{mode_id}"))
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(if active {
                    theme.palette.accent.with_alpha(0.18)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.palette.accent.with_alpha(0.55)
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
                    theme.palette.accent.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.world.fissure_mode = mode_id;
                    cx.notify();
                }))
                .child(mode_lbl),
        );
    }
    filter_bar = filter_bar.child(era_chips).child(mode_chips);

    let active_fissures: Vec<_> = snap
        .fissures
        .iter()
        .filter(|f| f.expiry_ms / 1_000 > now_sec)
        .collect();
    let filtered_fissures: Vec<_> = active_fissures
        .iter()
        .copied()
        .filter(|f| {
            view_state
                .fissure_era
                .is_none_or(|e| f.tier.eq_ignore_ascii_case(e))
        })
        .filter(|f| match view_state.fissure_mode {
            1 => !f.steel_path,
            2 => f.steel_path,
            _ => true,
        })
        .collect();

    let mut fissures_panel = section_panel(
        theme,
        IconName::Flame,
        "Void Fissures",
        Some(status_pill(
            format!(
                "{} shown / {} live",
                filtered_fissures.len(),
                active_fissures.len()
            ),
            theme.palette.primary,
        )),
    )
    .child(filter_bar);

    if filtered_fissures.is_empty() {
        fissures_panel = fissures_panel.child(empty_state(
            IconName::Flame,
            "No Matching Void Fissures",
            if active_fissures.is_empty() {
                i18n.t(MsgKey::WorldNoFissures)
            } else {
                "Try clearing the Era or Steel Path filter."
            },
            theme,
        ));
    } else {
        let mut fissure_grid = div().flex().flex_row().flex_wrap().gap(px(9.0)).p(px(12.0));
        for f in &filtered_fissures {
            let t_col = tier_color(&f.tier, theme);
            let node_line = if f.faction.is_empty() {
                f.node.clone()
            } else {
                format!("{} · {}", f.node, f.faction)
            };
            fissure_grid = fissure_grid.child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(252.0))
                    .rounded(px(9.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| {
                        s.bg(theme.palette.elevated.to_gpui_rgb())
                            .border_color(theme.strong_border())
                    })
                    .overflow_hidden()
                    .child(div().h(px(2.0)).w_full().bg(t_col.with_alpha(0.80)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .gap(px(8.0))
                            .p(px(11.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(game_icon(
                                                catalog,
                                                relic_era_icon_key(&f.tier),
                                                IconName::Sparkles,
                                                22.0,
                                                t_col,
                                            ))
                                            .child(status_pill(f.tier.clone(), t_col)),
                                    )
                                    .child(if f.steel_path {
                                        status_pill("Steel Path", theme.semantic.presence_ingame)
                                    } else if f.is_storm {
                                        status_pill("Void Storm", theme.palette.accent)
                                    } else {
                                        status_pill("Normal", theme.palette.muted)
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.palette.foreground.to_gpui_rgb())
                                            .child(f.mission_type.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(node_line),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .pt(px(6.0))
                                    .border_t_1()
                                    .border_color(theme.hairline_border())
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child("Expires in"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme.palette.accent.to_gpui_rgb())
                                            .child(format_countdown(f.expiry_ms, now_sec)),
                                    ),
                            ),
                    ),
            );
        }
        fissures_panel = fissures_panel.child(fissure_grid);
    }

    // 4. Live Ops 2-Column Panel: Dual-side Invasions + Nightwave/Baro
    let mut inv_body = div().flex().flex_col().gap(px(8.0)).p(px(12.0));
    if snap.invasions.is_empty() {
        inv_body = inv_body.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No active invasions reported in current world state."),
        );
    } else {
        for inv in snap.invasions.iter().take(8) {
            let pct = (inv.completion_pct / 100.0).clamp(0.0, 1.0) as f32;
            inv_body = inv_body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| s.border_color(theme.strong_border()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(inv.node.clone()),
                            )
                            .child(status_pill(
                                format!("{:.1}%", inv.completion_pct),
                                theme.palette.muted,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .gap(px(8.0))
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.palette.accent.to_gpui_rgb())
                                    .child(
                                        inv.attacker_reward
                                            .clone()
                                            .unwrap_or_else(|| "—".to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.palette.primary.to_gpui_rgb())
                                    .child(
                                        inv.defender_reward
                                            .clone()
                                            .unwrap_or_else(|| "—".to_owned()),
                                    ),
                            ),
                    )
                    .child(progress_bar(
                        pct,
                        theme.palette.accent,
                        theme.palette.elevated,
                        5.0,
                    )),
            );
        }
    }

    let mut ops_body = div().flex().flex_col().gap(px(10.0)).p(px(12.0));
    let baro_summary = match &snap.baro {
        Some(b) if b.active => format!(
            "Active at {} ({} items) — departs in {}",
            b.location,
            b.inventory.len(),
            format_countdown(b.expiry_ms, now_sec)
        ),
        Some(b) => format!(
            "Arriving at {} in {}",
            b.location,
            format_countdown(b.activation_ms, now_sec)
        ),
        None => "Offline — see Baro tab for historical visit planner.".to_owned(),
    };
    ops_body = ops_body
        .child(
            div()
                .p(px(11.0))
                .rounded(px(8.0))
                .bg(theme.bg_deep().to_gpui_rgb())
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
                            16.0,
                            theme.palette.primary,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.primary.to_gpui_rgb())
                                .child("Baro Ki'Teer"),
                        ),
                )
                .child(div().text_xs().child(baro_summary)),
        )
        .child(
            div()
                .p(px(11.0))
                .rounded(px(8.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.palette.accent.to_gpui_rgb())
                        .child("Nightwave & Live Feeds"),
                )
                .child(div().text_xs().child(format!(
                    "Nightwave Active Acts: {} · Bounties: {} · Vendor Weapons: {}",
                    snap.nightwave.as_ref().map_or(0, |n| n.active_acts.len()),
                    snap.bounties.len(),
                    snap.vendor_weapons.len()
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("WorldState Feed Source: {}", snap.source)),
                ),
        );

    let live_ops_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(12.0))
        .child(
            section_panel(
                theme,
                IconName::Swords,
                "Active Invasions",
                Some(status_pill(
                    format!("{} active", snap.invasions.len()),
                    theme.palette.accent,
                )),
            )
            .flex_1()
            .min_w(px(340.0))
            .child(inv_body),
        )
        .child(
            section_panel(theme, IconName::Sparkles, "Void Trader & Nightwave", None)
                .flex_1()
                .min_w(px(320.0))
                .child(ops_body),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            section_panel(theme, IconName::Globe, "Planetary & Duviri Cycles", None)
                .child(cycles_row),
        )
        .child(resets_row)
        .child(fissures_panel)
        .child(live_ops_row)
        .into_any_element()
}

fn render_arbis_tab(
    state: &WorldState,
    view_state: &WorldViewState,
    now_sec: u64,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let fav_only = view_state.arbi_favorites_only;
    let upcoming: Vec<_> = state
        .arbi_schedule
        .iter()
        .filter(|e| (e.epoch_sec as u64) + 3_600 >= now_sec)
        .filter(|e| !fav_only || state.favorite_arbi_nodes.contains(&e.node_id))
        .take(48)
        .collect();

    let display = if upcoming.is_empty() && !fav_only {
        state.arbi_schedule.iter().take(48).collect::<Vec<_>>()
    } else {
        upcoming
    };

    let fav_toggle = div()
        .id("arbi-fav-toggle")
        .cursor_pointer()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(if fav_only {
            theme.palette.primary.with_alpha(0.18)
        } else {
            theme.bg_deep().to_hsla()
        })
        .border_1()
        .border_color(if fav_only {
            theme.strong_border()
        } else {
            theme.hairline_border()
        })
        .text_xs()
        .text_color(if fav_only {
            theme.palette.primary.to_gpui_rgb()
        } else {
            theme.palette.foreground.to_gpui_rgb()
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.view_states.world.arbi_favorites_only =
                !this.view_states.world.arbi_favorites_only;
            cx.notify();
        }))
        .child(format!(
            "★ Favorites Only ({})",
            state.favorite_arbi_nodes.len()
        ))
        .into_any_element();

    let mut panel = section_panel(
        theme,
        IconName::Activity,
        format!(
            "Arbitration Schedule ({} entries cached)",
            format_int(state.arbi_schedule.len() as i64)
        ),
        Some(fav_toggle),
    );

    if display.is_empty() {
        panel = panel.child(empty_state(
            IconName::Activity,
            "No Arbitrations Matching Filter",
            "Refresh Catalog to sync browse.wf/arbys.txt or turn off Favorites Only.",
            theme,
        ));
    } else {
        for (idx, entry) in display.iter().enumerate() {
            let is_fav = state.favorite_arbi_nodes.contains(&entry.node_id);
            let node_id = entry.node_id.clone();
            let start_sec = entry.epoch_sec as u64;
            let end_sec = start_sec.saturating_add(3_600);
            let is_live = start_sec <= now_sec && now_sec < end_sec;
            let timing_str = if is_live {
                format!("LIVE · {} left", format_countdown(end_sec * 1_000, now_sec))
            } else if start_sec > now_sec {
                format!("In {}", format_countdown(start_sec * 1_000, now_sec))
            } else {
                format!("Epoch {}", entry.epoch_sec)
            };

            panel = panel.child(
                table_row_shell(idx, theme)
                    .child(
                        div()
                            .id(format!("arbi-fav-{idx}-{}", entry.node_id))
                            .cursor_pointer()
                            .p(px(4.0))
                            .rounded(px(4.0))
                            .on_click(cx.listener(move |this, _, _, _| {
                                this.dispatch(AppCommand::ToggleArbiFavorite {
                                    node_id: node_id.clone(),
                                });
                            }))
                            .child(ui_icon(
                                if is_fav {
                                    IconName::StarFill
                                } else {
                                    IconName::Star
                                },
                                15.0,
                                if is_fav {
                                    theme.palette.primary
                                } else {
                                    theme.palette.muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(if is_live {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(theme.palette.foreground.to_gpui_rgb())
                            .child(entry.node_id.clone()),
                    )
                    .child(if is_live {
                        status_pill(timing_str, theme.palette.success)
                    } else {
                        status_pill(timing_str, theme.palette.accent)
                    }),
            );
        }
    }

    panel.into_any_element()
}

fn render_dailies_tab(
    state: &WorldState,
    now_sec: u64,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let daily_done = DAILY_TASKS
        .iter()
        .filter(|(k, _)| state.checked_dailies.contains(*k))
        .count();
    let weekly_done = WEEKLY_TASKS
        .iter()
        .filter(|(k, _)| state.checked_dailies.contains(*k))
        .count();

    let mut daily_body =
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .child(div().pb(px(6.0)).child(progress_bar(
                daily_done as f32 / DAILY_TASKS.len() as f32,
                theme.palette.success,
                theme.palette.elevated,
                6.0,
            )));
    for (key, label) in DAILY_TASKS {
        let checked = state.checked_dailies.contains(*key);
        let key_owned = (*key).to_owned();
        daily_body = daily_body.child(
            div()
                .id(format!("daily-item-{key}"))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(if checked {
                    theme.palette.success.with_alpha(0.08)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if checked {
                    theme.palette.success.with_alpha(0.40)
                } else {
                    theme.hairline_border()
                })
                .hover(|s| s.border_color(theme.strong_border()))
                .on_click(cx.listener(move |this, _, _, _| {
                    this.dispatch(AppCommand::ToggleDailyPin {
                        key: key_owned.clone(),
                        checked: !checked,
                    });
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(ui_icon(
                            if checked {
                                IconName::CircleCheck
                            } else {
                                IconName::Clock
                            },
                            15.0,
                            if checked {
                                theme.palette.success
                            } else {
                                theme.palette.muted
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if checked {
                                    theme.palette.muted.to_gpui_rgb()
                                } else {
                                    theme.palette.foreground.to_gpui_rgb()
                                })
                                .child(*label),
                        ),
                )
                .child(status_pill(
                    if checked { "Done" } else { "Pending" },
                    if checked {
                        theme.palette.success
                    } else {
                        theme.palette.muted
                    },
                )),
        );
    }

    let mut weekly_body =
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .child(div().pb(px(6.0)).child(progress_bar(
                weekly_done as f32 / WEEKLY_TASKS.len() as f32,
                theme.palette.primary,
                theme.palette.elevated,
                6.0,
            )));
    for (key, label) in WEEKLY_TASKS {
        let checked = state.checked_dailies.contains(*key);
        let key_owned = (*key).to_owned();
        weekly_body = weekly_body.child(
            div()
                .id(format!("weekly-item-{key}"))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(if checked {
                    theme.palette.primary.with_alpha(0.08)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if checked {
                    theme.strong_border()
                } else {
                    theme.hairline_border()
                })
                .hover(|s| s.border_color(theme.strong_border()))
                .on_click(cx.listener(move |this, _, _, _| {
                    this.dispatch(AppCommand::ToggleDailyPin {
                        key: key_owned.clone(),
                        checked: !checked,
                    });
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(ui_icon(
                            if checked {
                                IconName::CircleCheck
                            } else {
                                IconName::Clock
                            },
                            15.0,
                            if checked {
                                theme.palette.primary
                            } else {
                                theme.palette.muted
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if checked {
                                    theme.palette.muted.to_gpui_rgb()
                                } else {
                                    theme.palette.foreground.to_gpui_rgb()
                                })
                                .child(*label),
                        ),
                )
                .child(status_pill(
                    if checked { "Done" } else { "Pending" },
                    if checked {
                        theme.palette.primary
                    } else {
                        theme.palette.muted
                    },
                )),
        );
    }

    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(14.0))
        .child(
            section_panel(
                theme,
                IconName::CircleCheck,
                format!("Daily Checklist ({daily_done}/{})", DAILY_TASKS.len()),
                Some(status_pill(
                    format!(
                        "Reset {}",
                        format_countdown(state.snapshot.daily_reset_ms, now_sec)
                    ),
                    theme.palette.accent,
                )),
            )
            .flex_1()
            .min_w(px(340.0))
            .child(daily_body),
        )
        .child(
            section_panel(
                theme,
                IconName::CircleCheck,
                format!("Weekly Checklist ({weekly_done}/{})", WEEKLY_TASKS.len()),
                Some(status_pill(
                    format!(
                        "Reset {}",
                        format_countdown(state.snapshot.weekly_reset_ms, now_sec)
                    ),
                    theme.palette.primary,
                )),
            )
            .flex_1()
            .min_w(px(340.0))
            .child(weekly_body),
        )
        .into_any_element()
}

fn render_baro_tab(
    state: &WorldState,
    catalog: &CatalogState,
    now_sec: u64,
    theme: &WarMonTheme,
    _i18n: &I18n,
) -> AnyElement {
    let mut root = div().flex().flex_col().gap(px(14.0));

    if let Some(ref b) = state.snapshot.baro {
        let status_lbl = if b.active {
            format!(
                "Active at {} · departs in {}",
                b.location,
                format_countdown(b.expiry_ms, now_sec)
            )
        } else {
            format!(
                "Arriving at {} in {}",
                b.location,
                format_countdown(b.activation_ms, now_sec)
            )
        };
        let mut live_panel = section_panel(
            theme,
            IconName::Sparkles,
            "Baro Ki'Teer — Live Visit",
            Some(status_pill(
                status_lbl,
                if b.active {
                    theme.palette.success
                } else {
                    theme.palette.primary
                },
            )),
        );
        if b.inventory.is_empty() {
            live_panel = live_panel.child(
                div()
                    .p(px(14.0))
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child("Baro is currently away in the Void. Browse historical visit cadences below."),
            );
        } else {
            // WFHelper-style Baro Stock Card Grid
            let mut stock_grid = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .p(px(12.0));
            for it in &b.inventory {
                stock_grid = stock_grid.child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(8.0))
                        .w(px(210.0))
                        .p(px(11.0))
                        .rounded(px(9.0))
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_1()
                        .border_color(theme.hairline_border())
                        .hover(|s| {
                            s.bg(theme.palette.elevated.to_gpui_rgb())
                                .border_color(theme.strong_border())
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(it.item_name.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .pt(px(6.0))
                                .border_t_1()
                                .border_color(theme.hairline_border())
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(game_icon(
                                            catalog,
                                            "ducats",
                                            IconName::Sparkles,
                                            14.0,
                                            theme.semantic.currency_ducats,
                                        ))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(
                                                    theme.semantic.currency_ducats.to_gpui_rgb(),
                                                )
                                                .child(format_int(i64::from(it.ducats))),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(game_icon(
                                            catalog,
                                            "credits",
                                            IconName::Coins,
                                            13.0,
                                            theme.semantic.currency_credits,
                                        ))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(
                                                    theme.semantic.currency_credits.to_gpui_rgb(),
                                                )
                                                .child(format_int(it.credits)),
                                        ),
                                ),
                        ),
                );
            }
            live_panel = live_panel.child(stock_grid);
        }
        root = root.child(live_panel);
    }

    let mut history_panel = section_panel(
        theme,
        IconName::Clock,
        "Baro Historical Visit Planner",
        Some(status_pill(
            format!("{} tracked items", state.baro_history.len()),
            theme.palette.accent,
        )),
    );
    if state.baro_history.is_empty() {
        history_panel = history_panel.child(empty_state(
            IconName::Sparkles,
            "No Historical Baro Data",
            "Sync Baro history or wait for the next Void Trader visit to populate return intervals.",
            theme,
        ));
    } else {
        for (idx, h) in state.baro_history.iter().take(40).enumerate() {
            let avg_str = h
                .avg_interval_days
                .map_or_else(|| "—".to_owned(), |d| format!("{d:.0}d avg"));
            let days_ago = ((now_sec as i64)
                .saturating_sub(h.last_seen_ms / 1_000)
                .max(0)) as f64
                / 86_400.0;
            let est_str = if h.overdue {
                "Overdue".to_owned()
            } else if let Some(next_ms) = h.estimated_next_ms {
                format!("~{}", format_countdown(next_ms.max(0) as u64, now_sec))
            } else {
                "—".to_owned()
            };
            history_panel = history_panel.child(
                table_row_shell(idx, theme)
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(h.item_name.clone()),
                    )
                    .child(status_pill(
                        format!("{} visits", h.appearances),
                        theme.palette.muted,
                    ))
                    .child(status_pill(
                        format!("{days_ago:.0}d ago · {avg_str}"),
                        theme.palette.accent,
                    ))
                    .child(status_pill(
                        est_str,
                        if h.overdue {
                            theme.palette.warning
                        } else {
                            theme.palette.primary
                        },
                    )),
            );
        }
    }
    root = root.child(history_panel);
    root.into_any_element()
}
