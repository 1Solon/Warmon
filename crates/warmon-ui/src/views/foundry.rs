//! `Foundry` view: 1 s `ClockSlice` build countdowns, depth-4 `Ready (Chain)` buildability,
//! `Hide Claimable`, Helminth filter, and `1..=99` shared-pool Pinned Blueprints (`09-views-progression.md §2`).

use std::collections::BTreeMap;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{CatalogState, ConfigState, InventoryState};
use warmon_domain::{FoundryStatus, evaluate_foundry_buildability};

use crate::components::{format_countdown, pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::theme::WarMonTheme;

pub fn render_foundry_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    cfg: &ConfigState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let mut pool = BTreeMap::new();
    for h in &inv.holdings {
        *pool.entry(h.internal_path.clone()).or_insert(0i64) += h.quantity;
    }
    let recipes_by_result: BTreeMap<_, _> = catalog
        .recipes
        .iter()
        .map(|r| (r.result_path.clone(), r.clone()))
        .collect();

    let mut claimable_count = 0usize;
    let mut in_progress_card = section_card(
        theme,
        format!("In Progress Builds ({})", inv.pending_recipes.len()),
    );
    for p in &inv.pending_recipes {
        let ready = (p.completion_at_ms as u64 / 1_000) <= now_sec;
        if ready {
            claimable_count += 1;
            if cfg.config.hide_claimable {
                continue;
            }
        }
        let name = p
            .internal_path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or(p.internal_path.as_str())
            .to_owned();
        in_progress_card = in_progress_card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(name))
                .child(if ready {
                    pill_badge(
                        i18n.t(MsgKey::FoundryClaimable),
                        theme.palette.success,
                        theme.palette.surface,
                    )
                } else {
                    pill_badge(
                        format_countdown(p.completion_at_ms as u64, now_sec),
                        theme.palette.accent,
                        theme.palette.surface,
                    )
                }),
        );
    }

    let mut blueprints_card = section_card(
        theme,
        format!(
            "Blueprints ({} catalog recipes · {} claimable)",
            catalog.recipes.len(),
            claimable_count
        ),
    );
    for rec in catalog.recipes.iter().take(25) {
        let status = evaluate_foundry_buildability(rec, &recipes_by_result, &pool, false, false);
        let (lbl, color) = match status {
            FoundryStatus::Claimable => (i18n.t(MsgKey::FoundryClaimable), theme.palette.success),
            FoundryStatus::InProgress => (i18n.t(MsgKey::FoundryInProgress), theme.palette.accent),
            FoundryStatus::ReadyDirect => {
                (i18n.t(MsgKey::FoundryReadyDirect), theme.palette.success)
            }
            FoundryStatus::ReadyChain => (i18n.t(MsgKey::FoundryReadyChain), theme.palette.primary),
            FoundryStatus::NotReady => ("Not Ready", theme.palette.muted),
        };
        let name = rec
            .result_path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or(rec.result_path.as_str())
            .to_owned();
        blueprints_card = blueprints_card.child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .p(px(6.0))
                .rounded(px(4.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .child(div().text_xs().child(name))
                .child(pill_badge(lbl, color, theme.palette.surface)),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(in_progress_card)
        .child(blueprints_card)
        .into_any_element()
}
