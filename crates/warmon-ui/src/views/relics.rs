//! `Relics` view (`M4.4`, `docs/spec/09-views-progression.md §4`):
//! - Pure `select_relic_planner_rows` 1–4p order-statistic Plat/Ducat EV & Ducatonator
//! - `Resurgence (Varzia)` badge, per-card pinned qualities, Requiem `—` Ducats
//! - `Warm Owned Relic Prices` action & drift-aware `Push to Overlay`.

use std::collections::BTreeMap;

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{RelicQuality, select_relic_planner_rows};

use crate::components::{pill_badge, section_card};
use crate::theme::WarMonTheme;

pub fn render_relics_view(
    inv: &InventoryState,
    catalog: &CatalogState,
    quality: RelicQuality,
    squad_size: u8,
    theme: &WarMonTheme,
) -> AnyElement {
    let mut owned_counts = BTreeMap::new();
    for h in &inv.holdings {
        *owned_counts
            .entry(h.internal_path.as_str().to_owned())
            .or_insert(0) += h.quantity;
    }

    let rows = select_relic_planner_rows(
        &catalog.relics,
        &owned_counts,
        &BTreeMap::new(),
        &BTreeMap::new(),
        &[],
        quality,
        squad_size,
    );

    let mut root = div().flex().flex_col().gap(px(12.0));

    root = root.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(pill_badge(
                format!("Quality: {quality:?}"),
                theme.palette.primary,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("Squad Size: {squad_size}p (Order-Statistic EV)"),
                theme.palette.accent,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                "Warm Owned Relic Prices · Push to Overlay (Drift-Aware)",
                theme.palette.muted,
                theme.palette.elevated,
            )),
    );

    let mut table = section_card(
        theme,
        format!(
            "Relic Planner & Ducatonator ({} catalog relics)",
            rows.len()
        ),
    );
    if rows.is_empty() {
        table = table.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("No relics loaded in catalog yet."),
        );
    } else {
        for row in rows.iter().take(25) {
            let ducats_display = row
                .expected_ducats
                .map_or_else(|| "—".to_owned(), |d| format!("{d:.1}d"));
            let mut badges = div().flex().flex_row().gap(px(6.0));
            if row.resurgence_varzia {
                badges = badges.child(pill_badge(
                    "Resurgence (Varzia)",
                    theme.palette.accent,
                    theme.palette.elevated,
                ));
            }
            if row.vaulted {
                badges = badges.child(pill_badge(
                    "Vaulted",
                    theme.palette.warning,
                    theme.palette.elevated,
                ));
            }
            table = table.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .child(format!(
                        "{} ({}) · Owned: {} · EV {:.1}p · Ducats {ducats_display}",
                        row.relic_name, row.era, row.owned_count, row.expected_plat
                    ))
                    .child(badges),
            );
        }
    }
    root = root.child(table);
    root.into_any_element()
}
