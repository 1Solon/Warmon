//! `Mastery` view: Claimable MR projection, Breakdown, Archon Shards, and 5 sub-tabs
//! (`Collection`, `Roadmap`, `Planned`, `Codex`, `Incarnon`) (`09-views-progression.md §3`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{CatalogState, InventoryState};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::theme::WarMonTheme;

pub fn render_mastery_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let mastered_count = inv.mastery_xp.iter().filter(|m| m.mastered).count();
    let total_xp: i64 = inv.mastery_xp.iter().map(|m| m.xp).sum();
    let est_mr = ((total_xp as f64) / 2_500.0).sqrt().floor() as i32;

    let summary = section_card(theme, i18n.t(MsgKey::MasteryTitle)).child(
        div()
            .flex()
            .flex_row()
            .gap(px(10.0))
            .child(pill_badge(
                format!("MR {est_mr}"),
                theme.palette.primary,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{mastered_count} Mastered"),
                theme.semantic.badge_mastered,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{} Catalog Entries", catalog.item_count),
                theme.palette.muted,
                theme.palette.elevated,
            )),
    );

    let tabs = div()
        .flex()
        .flex_row()
        .gap(px(6.0))
        .child(pill_badge(
            i18n.t(MsgKey::MasteryTabCollection),
            theme.palette.primary,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            i18n.t(MsgKey::MasteryTabRoadmap),
            theme.palette.muted,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            i18n.t(MsgKey::MasteryTabPlanned),
            theme.palette.muted,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            i18n.t(MsgKey::MasteryTabCodex),
            theme.palette.muted,
            theme.palette.elevated,
        ))
        .child(pill_badge(
            i18n.t(MsgKey::MasteryTabIncarnon),
            theme.palette.muted,
            theme.palette.elevated,
        ));

    let mut collection = section_card(theme, "Collection & Partial Rank-40 Tracking");
    for item in catalog.items.iter().take(20) {
        let mastered = inv
            .mastery_xp
            .iter()
            .any(|m| m.internal_path == item.internal_path && m.mastered);
        collection = collection.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(
                    div()
                        .text_xs()
                        .child(format!("{} ({})", item.name_en, item.category)),
                )
                .child(if mastered {
                    pill_badge(
                        "Mastered",
                        theme.semantic.badge_mastered,
                        theme.palette.surface,
                    )
                } else {
                    pill_badge("Unmastered", theme.palette.muted, theme.palette.surface)
                }),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(summary)
        .child(tabs)
        .child(collection)
        .into_any_element()
}
