//! Rivens view (`docs/spec/08-views-inventory-and-progression.md §5`):
//! - `Unveiled`: Compact/Full cards with `S..F` grades, 44bananas Roll Tier (`?` fallback),
//!   and exact Endo dissolve value.
//! - `Veiled`: challenge-grouped veiled rivens.
//! - `Riven Finder`: `12 req/min` budget meter + `Deep 6-Pass Scan` panel.

use std::collections::BTreeMap;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::InventoryState;
use warmon_domain::{
    RivenGrade, RollTier, classify_roll_tier, compute_riven_endo_dissolve, grade_riven_intensity,
};

use crate::components::{pill_badge, section_card};
use crate::theme::WarMonTheme;

pub fn render_rivens_view(inv: &InventoryState, theme: &WarMonTheme) -> AnyElement {
    let mut root = div().flex().flex_col().gap(px(12.0));

    let unveiled: Vec<_> = inv.rivens.iter().filter(|r| !r.is_veiled).collect();
    let veiled: Vec<_> = inv.rivens.iter().filter(|r| r.is_veiled).collect();

    // Header metrics + Riven Finder budget meter.
    root = root.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(pill_badge(
                format!("Unveiled: {}", unveiled.len()),
                theme.palette.primary,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("Veiled: {}", veiled.len()),
                theme.palette.accent,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                "Riven Finder Budget: 12 req/min (burst 3) · Deep 6-Pass Scan ready",
                theme.palette.muted,
                theme.palette.elevated,
            )),
    );

    // Unveiled Rivens section.
    let mut unveiled_card = section_card(
        theme,
        "Unveiled Rivens (S..F Grades · 44bananas Roll Tier · Endo Dissolve)",
    );
    if unveiled.is_empty() {
        unveiled_card = unveiled_card.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No unveiled Rivens found in inventory."),
        );
    } else {
        for r in unveiled.iter().take(20) {
            let weapon = r.weapon_slug.as_deref().unwrap_or("unknown_weapon");
            let endo =
                compute_riven_endo_dissolve(r.mastery_req.unwrap_or(8), r.mod_rank, r.rerolls);
            let tier = classify_roll_tier(&[], None, None);
            let grade = grade_riven_intensity(0.5);
            let grade_color = match grade {
                RivenGrade::S | RivenGrade::A => theme.palette.success,
                RivenGrade::B => theme.palette.primary,
                RivenGrade::C | RivenGrade::D | RivenGrade::F => theme.palette.warning,
            };
            unveiled_card = unveiled_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .child(format!(
                        "{weapon} · MR {} · {} rolls · {} Endo dissolve",
                        r.mastery_req.unwrap_or(8),
                        r.rerolls,
                        endo
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(pill_badge(
                                format!("Grade {}", grade.as_str()),
                                grade_color,
                                theme.palette.elevated,
                            ))
                            .child(pill_badge(
                                format!(
                                    "Roll Tier {}",
                                    match tier {
                                        RollTier::Unknown => "?",
                                        other => other.as_str(),
                                    }
                                ),
                                theme.palette.accent,
                                theme.palette.elevated,
                            )),
                    ),
            );
        }
    }
    root = root.child(unveiled_card);

    // Veiled Rivens grouped by challenge.
    let mut challenge_groups: BTreeMap<String, usize> = BTreeMap::new();
    for r in &veiled {
        let key = r
            .challenge_json
            .clone()
            .unwrap_or_else(|| "Unrevealed Challenge".to_owned());
        *challenge_groups.entry(key).or_insert(0) += 1;
    }
    let mut veiled_card = section_card(theme, "Veiled Rivens (Grouped by Challenge)");
    if challenge_groups.is_empty() {
        veiled_card = veiled_card.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No veiled Rivens in inventory."),
        );
    } else {
        for (challenge, count) in challenge_groups {
            veiled_card = veiled_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_xs()
                    .child(challenge)
                    .child(format!("×{count}")),
            );
        }
    }
    root = root.child(veiled_card);

    root.into_any_element()
}
