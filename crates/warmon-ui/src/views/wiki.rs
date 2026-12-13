//! Offline 3-mode `FTS5` `Wiki` view (`Item`, `Place`, `Enemy`) (`10-views-market-stats-wiki.md §4`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{CatalogState, WikiSearchMode, WikiSearchResult};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::theme::WarMonTheme;

pub fn render_wiki_view(
    mode: WikiSearchMode,
    catalog: &CatalogState,
    result: &WikiSearchResult,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let header = section_card(
        theme,
        format!(
            "{} — {:?} Mode ({} catalog items · {} relics indexed offline)",
            i18n.t(MsgKey::WikiTitle),
            mode,
            catalog.item_count,
            catalog.relic_count
        ),
    )
    .child(
        div()
            .text_xs()
            .text_color(theme.palette.muted.to_gpui_rgb())
            .child(if result.query.len() < 2 {
                i18n.t(MsgKey::WikiMinChars).to_owned()
            } else if result.truncated {
                i18n.t(MsgKey::WikiTruncatedBanner).to_owned()
            } else {
                format!(
                    "Query {:?} — {} items, {} drop sources",
                    result.query,
                    result.items.len(),
                    result.drops.len()
                )
            }),
    );

    let mut results_card = section_card(theme, "Results");
    if result.items.is_empty() && result.drops.is_empty() {
        // Show top indexed catalog items as quick-browse offline reference when search is blank.
        for item in catalog.items.iter().take(15) {
            results_card = results_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .p(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .items_center()
                            .child(pill_badge(
                                WarMonImageCache::fallback_glyph(&item.category),
                                theme.palette.accent,
                                theme.palette.surface,
                            ))
                            .child(div().text_xs().child(item.name_en.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(6.0))
                            .child(pill_badge(
                                item.category.clone(),
                                theme.palette.muted,
                                theme.palette.surface,
                            ))
                            .child(if item.vaulted {
                                pill_badge(
                                    "Vaulted",
                                    theme.semantic.badge_vaulted,
                                    theme.palette.surface,
                                )
                            } else {
                                pill_badge("Active", theme.palette.success, theme.palette.surface)
                            }),
                    ),
            );
        }
    } else {
        for hit in result.items.iter().take(50) {
            results_card = results_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .p(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .child(div().text_xs().child(hit.name_en.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(hit.category.clone()),
                    ),
            );
        }
        for drop in result.drops.iter().take(50) {
            results_card = results_card.child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .p(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .child(div().text_xs().child(format!(
                        "[{}] {} @ {}",
                        drop.source_kind, drop.item_name, drop.location
                    )))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.accent.to_gpui_rgb())
                            .child(format!("{:.2}%", drop.chance * 100.0)),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(results_card)
        .into_any_element()
}
