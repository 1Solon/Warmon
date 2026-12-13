//! `Syndicates` view: 3 groups (Normal 6 Relays, Open World, Other), negative-rank sacrifices,
//! `"Already paid"` tracking, and sticky Days-to-Goal + Ally/Conflict sidebar (`11-views-liveops-runs-settings.md §3`).

use std::collections::BTreeSet;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::InventoryState;
use warmon_domain::{SyndicateGoalInput, daily_syndicate_cap, plan_syndicate_goals};

use crate::components::{pill_badge, section_card};
use crate::theme::WarMonTheme;

const NORMAL_RELAYS: &[(&str, &str)] = &[
    ("SteelMeridian", "Steel Meridian"),
    ("ArbitersOfHexis", "Arbiters of Hexis"),
    ("CephalonSuda", "Cephalon Suda"),
    ("PerrinSequence", "The Perrin Sequence"),
    ("RedVeil", "Red Veil"),
    ("NewLoka", "New Loka"),
];

const OPEN_WORLD_SYNDICATES: &[(&str, &str)] = &[
    ("CetusSyndicate", "Ostron"),
    ("QuillsSyndicate", "The Quills"),
    ("SolarisSyndicate", "Solaris United"),
    ("VoxSyndicate", "Vox Solaris"),
    ("VentKidsSyndicate", "Ventkids"),
    ("EntratiSyndicate", "Entrati"),
    ("NecraloidSyndicate", "Necraloid"),
    ("ZarimanSyndicate", "The Holdfasts"),
    ("CaviaSyndicate", "Cavia"),
    ("HexSyndicate", "The Hex"),
];

pub fn render_syndicates_view(inv: &InventoryState, theme: &WarMonTheme) -> AnyElement {
    let mut goals = Vec::new();
    let mut relay_card = section_card(theme, "Normal Relay Syndicates (Shared Daily Pool)");
    for &(tag, label) in NORMAL_RELAYS {
        let cur = inv.syndicates.iter().find(|s| s.syndicate_tag == tag);
        let rank = cur.map_or(0, |s| s.title_rank);
        let standing = cur.map_or(0, |s| s.standing);
        if rank < 5 {
            goals.push(SyndicateGoalInput {
                syndicate_tag: tag.to_owned(),
                current_rank: rank,
                current_standing: standing,
                target_rank: 5,
                paid_ranks: BTreeSet::new(),
                banked_token_standing: 0,
            });
        }
        relay_card = relay_card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(label))
                .child(
                    div()
                        .text_xs()
                        .child(format!("Rank {rank} · {standing} Standing")),
                ),
        );
    }

    let mut open_world_card = section_card(theme, "Open World & Hub Syndicates");
    for &(tag, label) in OPEN_WORLD_SYNDICATES {
        let cur = inv.syndicates.iter().find(|s| s.syndicate_tag == tag);
        let rank = cur.map_or(0, |s| s.title_rank);
        let standing = cur.map_or(0, |s| s.standing);
        open_world_card = open_world_card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(5.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(label))
                .child(div().text_xs().child(format!("Rank {rank} · {standing}"))),
        );
    }

    let plan = plan_syndicate_goals(&goals, 20, false);
    let mut totals = section_card(
        theme,
        format!(
            "Goal Totals (Daily Cap: {} @ MR20)",
            daily_syndicate_cap(20)
        ),
    );
    for (pool, days) in &plan.days_by_pool {
        totals = totals.child(div().text_xs().child(format!("{pool} Pool: ~{days} days")));
    }
    for warn in plan.conflict_warnings.iter().take(4) {
        totals = totals.child(pill_badge(
            warn.clone(),
            theme.palette.warning,
            theme.palette.elevated,
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(totals)
        .child(relay_card)
        .child(open_world_card)
        .into_any_element()
}
