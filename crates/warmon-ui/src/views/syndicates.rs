//! `Syndicates` view: Relay, Open World, and Other syndicates with rank standing progress bars,
//! negative-rank warning colors, daily standing cap calculator, and Days-to-Goal planner.

use std::collections::BTreeSet;

use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{SyndicateGoalInput, daily_syndicate_cap, plan_syndicate_goals};

use crate::components::{
    format_int, game_icon, kpi_card, kpi_card_with_icon, page_header_with_icon, progress_bar,
    section_panel, status_pill,
};
use crate::theme::WarMonTheme;

const NORMAL_RELAYS: &[(&str, &str)] = &[
    ("SteelMeridianSyndicate", "Steel Meridian"),
    ("ArbitersSyndicate", "Arbiters of Hexis"),
    ("CephalonSudaSyndicate", "Cephalon Suda"),
    ("PerrinSyndicate", "The Perrin Sequence"),
    ("RedVeilSyndicate", "Red Veil"),
    ("NewLokaSyndicate", "New Loka"),
];

const OPEN_WORLD_SYNDICATES: &[(&str, &str)] = &[
    ("CetusSyndicate", "Ostron (Cetus)"),
    ("QuillsSyndicate", "The Quills"),
    ("SolarisSyndicate", "Solaris United"),
    ("VoxSyndicate", "Vox Solaris"),
    ("VentKidsSyndicate", "Ventkids"),
    ("EntratiSyndicate", "Entrati (Deimos)"),
    ("NecraloidSyndicate", "Necraloid"),
    ("ZarimanSyndicate", "The Holdfasts"),
    ("EntratiLabSyndicate", "Cavia (Sanctum)"),
    ("HexSyndicate", "The Hex (1999)"),
];

fn rank_cap(rank: i32) -> i64 {
    match rank {
        0 => 5_000,
        1 => 22_000,
        -1 | 2 => 44_000,
        3 => 70_000,
        4 => 99_000,
        _ => 132_000,
    }
}

fn find_standing<'a>(
    inv: &'a InventoryState,
    tag: &str,
) -> Option<&'a warmon_domain::SyndicateStanding> {
    let short = tag.trim_end_matches("Syndicate");
    inv.syndicates.iter().find(|s| {
        s.syndicate_tag.eq_ignore_ascii_case(tag)
            || s.syndicate_tag.eq_ignore_ascii_case(short)
            || s.syndicate_tag.contains(short)
    })
}

fn render_syndicate_card(label: &str, rank: i32, standing: i64, theme: &WarMonTheme) -> AnyElement {
    let cap = rank_cap(rank);
    let frac = (standing.abs() as f32 / cap.max(1) as f32).clamp(0.0, 1.0);
    let color = if rank < 0 {
        theme.palette.danger
    } else if rank >= 5 {
        theme.palette.success
    } else if rank >= 3 {
        theme.palette.primary
    } else {
        theme.palette.accent
    };

    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(10.0))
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
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(label.to_owned()),
                )
                .child(status_pill(format!("Rank {rank}"), color)),
        )
        .child(progress_bar(frac, color, theme.palette.elevated, 5.0))
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(format!("{} / {}", format_int(standing), format_int(cap)))
                .child(format!("{:.0}%", frac * 100.0)),
        )
        .into_any_element()
}

pub fn render_syndicates_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    theme: &WarMonTheme,
) -> AnyElement {
    let total_xp: i64 = inv.mastery_xp.iter().map(|m| m.xp).sum();
    let est_mr = (((total_xp as f64) / 2_500.0).sqrt().floor() as i32).clamp(1, 34);
    let daily_cap = daily_syndicate_cap(est_mr);

    let mut goals = Vec::new();
    let mut relay_body = div().flex().flex_col().gap(px(8.0)).p(px(14.0));
    let mut max_rank_count = 0usize;

    for &(tag, label) in NORMAL_RELAYS {
        let cur = find_standing(inv, tag);
        let rank = cur.map_or(0, |s| s.title_rank);
        let standing = cur.map_or(0, |s| s.standing);
        if rank >= 5 {
            max_rank_count += 1;
        } else {
            goals.push(SyndicateGoalInput {
                syndicate_tag: tag.to_owned(),
                current_rank: rank,
                current_standing: standing,
                target_rank: 5,
                paid_ranks: BTreeSet::new(),
                banked_token_standing: 0,
            });
        }
        relay_body = relay_body.child(render_syndicate_card(label, rank, standing, theme));
    }

    let mut open_world_body = div().flex().flex_col().gap(px(8.0)).p(px(14.0));
    for &(tag, label) in OPEN_WORLD_SYNDICATES {
        let cur = find_standing(inv, tag);
        let rank = cur.map_or(0, |s| s.title_rank);
        let standing = cur.map_or(0, |s| s.standing);
        if rank >= 5 {
            max_rank_count += 1;
        }
        open_world_body =
            open_world_body.child(render_syndicate_card(label, rank, standing, theme));
    }

    let plan = plan_syndicate_goals(&goals, est_mr, false);

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_syndicates",
            IconName::Shield,
            22.0,
            theme.palette.primary,
        ),
        "Syndicates",
        "Relay, Open World, and Hub syndicate standing, rank progress, and Days-to-Goal estimates",
        Some(status_pill(
            format!("Daily Cap: {} (MR {est_mr})", format_int(daily_cap)),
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
                "nav_syndicates",
                IconName::Shield,
                18.0,
                theme.palette.primary,
            ),
            "DAILY STANDING CAP",
            format_int(daily_cap),
            format!("Calculated at MR {est_mr}"),
            theme.palette.primary,
            theme,
        ))
        .child(kpi_card(
            IconName::CircleCheck,
            "MAX RANK (R5)",
            max_rank_count.to_string(),
            format!("of {} tracked syndicates", inv.syndicates.len()),
            theme.palette.success,
            theme,
        ))
        .child(kpi_card(
            IconName::Clock,
            "ACTIVE GOALS",
            goals.len().to_string(),
            format!("{} conflict warning(s)", plan.conflict_warnings.len()),
            theme.palette.accent,
            theme,
        ));

    let mut goal_body = div().flex().flex_row().flex_wrap().gap(px(8.0)).p(px(14.0));
    for (pool, days) in &plan.days_by_pool {
        goal_body = goal_body.child(status_pill(
            format!("{pool}: ~{days} days to Rank 5"),
            theme.palette.accent,
        ));
    }
    for warn in plan.conflict_warnings.iter().take(4) {
        goal_body = goal_body.child(status_pill(warn.clone(), theme.palette.warning));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .child(kpis)
        .child(
            section_panel(
                theme,
                IconName::Target,
                "Days-to-Goal & Conflict Planner",
                None,
            )
            .child(goal_body),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(14.0))
                .child(
                    section_panel(
                        theme,
                        IconName::Shield,
                        "Relay Syndicates (Shared Pool)",
                        None,
                    )
                    .flex_1()
                    .min_w(px(340.0))
                    .child(relay_body),
                )
                .child(
                    section_panel(theme, IconName::Globe, "Open World & Hub Syndicates", None)
                        .flex_1()
                        .min_w(px(340.0))
                        .child(open_world_body),
                ),
        )
        .into_any_element()
}
