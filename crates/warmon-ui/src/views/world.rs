//! `World` 4-tab view (`World` 14 sections, `Arbis` 1-year schedule, `Dailies` UTC checklist,
//! `Baro` local historical visit planner) (`docs/spec/11-views-liveops-runs-settings.md §2`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::WorldState;

use crate::components::{format_countdown, pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::router::WorldTab;
use crate::theme::WarMonTheme;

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

pub fn render_world_view(
    tab: WorldTab,
    state: &WorldState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    match tab {
        WorldTab::World => render_world_sections(state, now_sec, theme, i18n),
        WorldTab::Arbis => render_arbis_tab(state, now_sec, theme),
        WorldTab::Dailies => render_dailies_tab(state, now_sec, theme),
        WorldTab::Baro => render_baro_tab(state, theme, i18n),
    }
}

fn render_world_sections(
    state: &WorldState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let snap = &state.snapshot;

    // 1. Planetary Cycles (5 cycles with 1s ClockSlice countdowns)
    let mut cycles_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for c in &snap.cycles {
        cycles_row = cycles_row.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(8.0))
                .min_w(px(140.0))
                .rounded(px(6.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(c.label.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(format!("{} -> {}", c.state, c.next_state)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.accent.to_gpui_rgb())
                        .child(format_countdown(c.expiry_ms, now_sec)),
                ),
        );
    }

    // 2. Reset Timers & Steel Path Honors
    let resets_card = section_card(theme, "Reset Timers & Steel Path Honors")
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .child(div().text_xs().child(format!(
                    "Daily Reset (00:00 UTC): {}",
                    format_countdown(snap.daily_reset_ms, now_sec)
                )))
                .child(div().text_xs().child(format!(
                    "Weekly Reset (Mon 00:00 UTC): {}",
                    format_countdown(snap.weekly_reset_ms, now_sec)
                )))
                .child(div().text_xs().child(format!(
                    "Coda / Tenet 4-Day Reset: {}",
                    format_countdown(snap.coda_tenet_reset_ms, now_sec)
                ))),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.primary.to_gpui_rgb())
                .child(format!(
                    "Steel Path Honors: {} (Next: {})",
                    snap.steel_path_honor, snap.steel_path_next_honor
                )),
        );

    // 3. Void Fissures
    let mut fissures_card = section_card(
        theme,
        format!("Void Fissures ({} active)", snap.fissures.len()),
    );
    if snap.fissures.is_empty() {
        fissures_card = fissures_card.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(i18n.t(MsgKey::WorldNoFissures).to_owned()),
        );
    } else {
        for f in snap.fissures.iter().take(12) {
            fissures_card = fissures_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .p(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .child(div().text_xs().child(format!(
                        "[{}] {} — {}{}",
                        f.tier,
                        f.node,
                        f.mission_type,
                        if f.steel_path { " (SP)" } else { "" }
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.accent.to_gpui_rgb())
                            .child(format_countdown(f.expiry_ms, now_sec)),
                    ),
            );
        }
    }

    // 4. Baro Live, Darvo, Invasions, Nightwave, Sortie/Archon, Vendors, Bounties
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
        None => "Offline — view Baro tab for local historical visit planner.".to_owned(),
    };

    let live_ops_card = section_card(
        theme,
        "Live Operations (Baro · Invasions · Nightwave · Sortie · Archon)",
    )
    .child(
        div()
            .text_xs()
            .child(format!("Baro Ki'Teer: {baro_summary}")),
    )
    .child(div().text_xs().child(format!(
        "Invasions: {} active · Bounties: {} pools · Vendor Weapons: {}",
        snap.invasions.len(),
        snap.bounties.len(),
        snap.vendor_weapons.len()
    )))
    .child(div().text_xs().child(format!(
        "Nightwave Active Acts: {} · Source: {}",
        snap.nightwave.as_ref().map_or(0, |n| n.active_acts.len()),
        snap.source
    )));

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(section_card(theme, "Planetary Cycles").child(cycles_row))
        .child(resets_card)
        .child(fissures_card)
        .child(live_ops_card)
        .into_any_element()
}

fn render_arbis_tab(state: &WorldState, now_sec: u64, theme: &WarMonTheme) -> AnyElement {
    let mut card = section_card(
        theme,
        format!(
            "Arbitration Schedule ({} entries cached)",
            state.arbi_schedule.len()
        ),
    );
    let upcoming: Vec<_> = state
        .arbi_schedule
        .iter()
        .filter(|e| (e.epoch_sec as u64) + 3_600 >= now_sec)
        .take(24)
        .collect();
    let display = if upcoming.is_empty() {
        state.arbi_schedule.iter().take(24).collect::<Vec<_>>()
    } else {
        upcoming
    };

    for entry in display {
        let is_fav = state.favorite_arbi_nodes.contains(&entry.node_id);
        card = card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(format!(
                    "{} {}",
                    if is_fav { "★" } else { "☆" },
                    entry.node_id
                )))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("UTC epoch {}", entry.epoch_sec)),
                ),
        );
    }
    card.into_any_element()
}

fn render_dailies_tab(state: &WorldState, now_sec: u64, theme: &WarMonTheme) -> AnyElement {
    let mut daily_card = section_card(
        theme,
        format!(
            "Daily Checklist — Resets in {}",
            format_countdown(state.snapshot.daily_reset_ms, now_sec)
        ),
    );
    for (key, label) in DAILY_TASKS {
        let checked = state.checked_dailies.contains(*key);
        daily_card = daily_card.child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .p(px(4.0))
                .child(div().text_xs().child(if checked { "[x]" } else { "[ ]" }))
                .child(div().text_xs().child(*label)),
        );
    }

    let mut weekly_card = section_card(
        theme,
        format!(
            "Weekly Checklist — Resets in {}",
            format_countdown(state.snapshot.weekly_reset_ms, now_sec)
        ),
    );
    for (key, label) in WEEKLY_TASKS {
        let checked = state.checked_dailies.contains(*key);
        weekly_card = weekly_card.child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .p(px(4.0))
                .child(div().text_xs().child(if checked { "[x]" } else { "[ ]" }))
                .child(div().text_xs().child(*label)),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(daily_card)
        .child(weekly_card)
        .into_any_element()
}

fn render_baro_tab(state: &WorldState, theme: &WarMonTheme, i18n: &I18n) -> AnyElement {
    let mut card = section_card(
        theme,
        format!(
            "Baro Ki'Teer Local Historical Planner ({} tracked items)",
            state.baro_history.len()
        ),
    );
    for item in state.baro_history.iter().take(40) {
        let avg_str = item
            .median_interval_days
            .map_or_else(|| "—".to_owned(), |d| format!("{d:.0}d median"));
        card = card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .items_center()
                        .child(div().text_xs().child(item.item_name.clone()))
                        .child(pill_badge(
                            format!("{}x", item.appearances),
                            theme.palette.accent,
                            theme.palette.surface,
                        ))
                        .child(if item.overdue {
                            pill_badge(
                                i18n.t(MsgKey::WorldBaroOverdue),
                                theme.palette.warning,
                                theme.palette.surface,
                            )
                        } else {
                            pill_badge(avg_str.clone(), theme.palette.muted, theme.palette.surface)
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.semantic.currency_ducats.to_gpui_rgb())
                        .child(
                            item.ducats
                                .map_or_else(|| "—".to_owned(), |d| format!("{d} Ducats")),
                        ),
                ),
        );
    }
    card.into_any_element()
}
