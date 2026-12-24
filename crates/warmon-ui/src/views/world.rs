//! WFHelper-style `World` 4-tab view (`World` planetary cycle cards, high-density Void Fissure
//! cards, dual-side Invasions, `Arbis` schedule with favorite toggles, `Dailies` interactive UTC
//! checklist with progress bars, and `Baro` card grid + local visit planner).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{AppCommand, CatalogState, InventoryState, WorldState};
use warmon_domain::NavEntry;

use crate::components::{
    currency_readout, empty_state_with_icon, filter_chip, format_countdown, format_int, game_icon,
    icon_button, kpi_card_with_icon, progress_bar, relic_era_icon_key, section_panel_with_icon,
    status_pill, subtle_tag, table_row_shell, ui_icon, world_cycle_icon_key,
};
use crate::i18n::{I18n, MsgKey};
use crate::nav::nav_icon;
use crate::router::WorldTab;
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::WorldViewState;

const FISSURE_ERAS: [Option<&str>; 7] = [
    None,
    Some("Lith"),
    Some("Meso"),
    Some("Neo"),
    Some("Axi"),
    Some("Requiem"),
    Some("Omnia"),
];

pub(crate) fn cycle_state_color(state: &str, theme: &WarMonTheme) -> HexColor {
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

pub(crate) fn fissure_tier_color(tier: &str, theme: &WarMonTheme) -> HexColor {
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

pub(crate) fn baro_status_text(
    baro: Option<&warmon_domain::BaroLiveState>,
    now_sec: u64,
    offline_fallback: &str,
) -> String {
    match baro {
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
        None => offline_fallback.to_owned(),
    }
}

pub(crate) fn render_cycle_card(
    cycle: &warmon_domain::PlanetaryCycle,
    catalog: &CatalogState,
    now_sec: u64,
    theme: &WarMonTheme,
) -> AnyElement {
    let cycle = cycle.projected_at(now_sec.saturating_mul(1_000));
    let col = cycle_state_color(&cycle.state, theme);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(184.0))
        .rounded(theme.radius_sm())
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
                                        .size(px(34.0))
                                        .rounded(theme.radius_sm())
                                        .bg(theme.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(theme.hairline_border())
                                        .child(game_icon(
                                            catalog,
                                            world_cycle_icon_key(&cycle.label),
                                            cycle_icon(&cycle.state),
                                            24.0,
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
                                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                                .child(cycle.label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.palette.muted.to_gpui_rgb())
                                                .child(format!("Next: {}", cycle.next_state)),
                                        ),
                                ),
                        )
                        .child(subtle_tag(cycle.state.clone(), col, None)),
                )
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(format_countdown(cycle.expiry_ms, now_sec)),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn render_world_view(
    tab: WorldTab,
    state: &WorldState,
    inventory: &InventoryState,
    catalog: &CatalogState,
    view_state: &WorldViewState,
    dailies_search_slot: AnyElement,
    dailies_custom_slot: AnyElement,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    match tab {
        WorldTab::World => (
            render_world_sections(state, catalog, view_state, now_sec, theme, i18n, cx),
            Vec::new(),
        ),
        WorldTab::Arbis => (
            render_arbis_tab(state, catalog, view_state, now_sec, theme, cx),
            Vec::new(),
        ),
        WorldTab::Dailies => crate::views::dailies::render_dailies_view(
            state,
            inventory,
            catalog,
            view_state,
            dailies_search_slot,
            dailies_custom_slot,
            now_sec,
            theme,
            cx,
        ),
        WorldTab::Baro => (
            render_baro_tab(state, catalog, now_sec, theme, i18n),
            Vec::new(),
        ),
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

    // 1. Planetary Cycles Cards (shared with Dashboard)
    let mut cycles_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .p(px(12.0));
    for c in &snap.cycles {
        cycles_row = cycles_row.child(render_cycle_card(c, catalog, now_sec, theme));
    }

    // 2. Reset timers strip + Steel Path Honor
    let resets_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "world_sortie",
                IconName::Clock,
                16.0,
                theme.palette.accent,
            ),
            "DAILY RESET (00:00 UTC)",
            format_countdown(snap.daily_reset_ms, now_sec),
            "Sortie · Focus · Syndicate Caps",
            theme.palette.accent,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "world_archon",
                IconName::Clock,
                18.0,
                theme.semantic.presence_ingame,
            ),
            "WEEKLY RESET (MON UTC)",
            format_countdown(snap.weekly_reset_ms, now_sec),
            "Archon · Netracells · Circuit",
            theme.semantic.presence_ingame,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "world_holokey",
                IconName::Swords,
                18.0,
                theme.palette.warning,
            ),
            "CODA / TENET ROTATION",
            format_countdown(snap.coda_tenet_reset_ms, now_sec),
            "Ergo Glast & Eleanor 4-day cycle",
            theme.palette.warning,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "world_steel_path",
                IconName::Shield,
                18.0,
                theme.palette.primary,
            ),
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

    let mut era_chips = div().flex().flex_row().flex_wrap().gap(px(4.0));
    for era in FISSURE_ERAS {
        let active = view_state.fissure_era == era;
        let label = era.unwrap_or("All Eras");
        let icon_opt = era.map(|era_name| {
            game_icon(
                catalog,
                relic_era_icon_key(era_name),
                IconName::Sparkles,
                14.0,
                fissure_tier_color(era_name, theme),
            )
        });
        era_chips = era_chips.child(
            filter_chip(
                format!("world-fissure-era-{label}"),
                label,
                icon_opt,
                active,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view_states.world.fissure_era = era;
                cx.notify();
            })),
        );
    }

    let mut mode_chips = div().flex().flex_row().gap(px(4.0));
    for (mode_id, mode_lbl) in [(0u8, "All Modes"), (1, "Normal"), (2, "Steel Path")] {
        let active = view_state.fissure_mode == mode_id;
        mode_chips = mode_chips.child(
            filter_chip(
                format!("world-fissure-mode-{mode_id}"),
                mode_lbl,
                None,
                active,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view_states.world.fissure_mode = mode_id;
                cx.notify();
            })),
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

    let mut fissures_panel = section_panel_with_icon(
        theme,
        game_icon(
            catalog,
            "world_fissure",
            IconName::Flame,
            16.0,
            theme.palette.primary,
        ),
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
        fissures_panel = fissures_panel.child(empty_state_with_icon(
            game_icon(
                catalog,
                "world_fissure",
                IconName::Flame,
                22.0,
                theme.palette.muted,
            ),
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
            let t_col = fissure_tier_color(&f.tier, theme);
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
                    .rounded(theme.radius_sm())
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
                    .rounded(theme.radius_sm())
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
    let baro_summary = baro_status_text(
        snap.baro.as_ref(),
        now_sec,
        "Offline — see Baro tab for historical visit planner.",
    );
    ops_body = ops_body
        .child(
            div()
                .p(px(11.0))
                .rounded(theme.radius_sm())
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
                .rounded(theme.radius_sm())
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
            section_panel_with_icon(
                theme,
                game_icon(
                    catalog,
                    "world_invasion",
                    IconName::Swords,
                    16.0,
                    theme.palette.primary,
                ),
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
            section_panel_with_icon(
                theme,
                game_icon(
                    catalog,
                    "world_nightwave",
                    IconName::Sparkles,
                    16.0,
                    theme.palette.primary,
                ),
                "Void Trader & Nightwave",
                None,
            )
            .flex_1()
            .min_w(px(320.0))
            .child(ops_body),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            section_panel_with_icon(
                theme,
                nav_icon(catalog, NavEntry::World, 16.0, theme.palette.primary),
                "Planetary & Duviri Cycles",
                None,
            )
            .child(cycles_row),
        )
        .child(resets_row)
        .child(fissures_panel)
        .child(live_ops_row)
        .into_any_element()
}

fn render_arbis_tab(
    state: &WorldState,
    catalog: &CatalogState,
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

    let fav_toggle = filter_chip(
        "arbi-fav-toggle",
        format!("Favorites Only ({})", state.favorite_arbi_nodes.len()),
        Some(ui_icon(
            if fav_only {
                IconName::StarFill
            } else {
                IconName::Star
            },
            12.0,
            if fav_only {
                theme.palette.primary
            } else {
                theme.palette.muted
            },
        )),
        fav_only,
        theme,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.world.arbi_favorites_only = !this.view_states.world.arbi_favorites_only;
        cx.notify();
    }))
    .into_any_element();

    let mut panel = section_panel_with_icon(
        theme,
        game_icon(
            catalog,
            "world_arbi",
            IconName::Activity,
            16.0,
            theme.palette.primary,
        ),
        format!(
            "Arbitration Schedule ({} entries cached)",
            format_int(state.arbi_schedule.len() as i64)
        ),
        Some(fav_toggle),
    );

    if display.is_empty() {
        panel = panel.child(empty_state_with_icon(
            game_icon(
                catalog,
                "world_arbi",
                IconName::Activity,
                22.0,
                theme.palette.muted,
            ),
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
                        icon_button(
                            format!("arbi-fav-{idx}-{}", entry.node_id),
                            if is_fav {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            },
                            15.0,
                            24.0,
                            if is_fav {
                                theme.palette.primary
                            } else {
                                theme.palette.muted
                            },
                            false,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, _| {
                            this.dispatch(AppCommand::ToggleArbiFavorite {
                                node_id: node_id.clone(),
                            });
                        })),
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
        let mut live_panel = section_panel_with_icon(
            theme,
            game_icon(
                catalog,
                "ducats",
                IconName::Sparkles,
                16.0,
                theme.palette.primary,
            ),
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
                        .rounded(theme.radius_sm())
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
                                .child(currency_readout(
                                    catalog,
                                    "ducats",
                                    IconName::Sparkles,
                                    format_int(i64::from(it.ducats)),
                                    theme.semantic.currency_ducats,
                                    theme.semantic.currency_ducats,
                                    14.0,
                                ))
                                .child(currency_readout(
                                    catalog,
                                    "credits",
                                    IconName::Coins,
                                    format_int(it.credits),
                                    theme.semantic.currency_credits,
                                    theme.semantic.currency_credits,
                                    13.0,
                                )),
                        ),
                );
            }
            live_panel = live_panel.child(stock_grid);
        }
        root = root.child(live_panel);
    }

    let mut history_panel = section_panel_with_icon(
        theme,
        game_icon(
            catalog,
            "ducats",
            IconName::Clock,
            16.0,
            theme.palette.primary,
        ),
        "Baro Historical Visit Planner",
        Some(status_pill(
            format!("{} tracked items", state.baro_history.len()),
            theme.palette.accent,
        )),
    );
    if state.baro_history.is_empty() {
        history_panel = history_panel.child(empty_state_with_icon(
            game_icon(
                catalog,
                "ducats",
                IconName::Sparkles,
                22.0,
                theme.palette.muted,
            ),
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
