//! Offline 3-mode `FTS5` `Wiki` view (`Item`, `Place`, `Enemy`) with live search input,
//! item artwork thumbnails, drop chance tables, and click-to-inspect.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{CatalogState, WikiSearchMode, WikiSearchResult};
use warmon_domain::NavEntry;

use crate::components::{
    InspectorTarget, category_accent, empty_state, format_int, item_artwork,
    section_panel_with_icon, status_pill, table_row_shell,
};
use crate::i18n::{I18n, MsgKey};
use crate::nav::nav_icon;
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;

#[allow(clippy::too_many_arguments)]
pub fn render_wiki_view(
    mode: WikiSearchMode,
    catalog: &CatalogState,
    result: &WikiSearchResult,
    search_slot: AnyElement,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let status_text = if result.query.trim().len() < 2 {
        i18n.t(MsgKey::WikiMinChars).to_owned()
    } else if result.truncated {
        i18n.t(MsgKey::WikiTruncatedBanner).to_owned()
    } else {
        format!(
            "Found {} items · {} drop sources for \"{}\"",
            result.items.len(),
            result.drops.len(),
            result.query
        )
    };

    let search_bar = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(search_slot)
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(status_text)
                .child(format!(
                    "{} items · {} relics offline FTS5",
                    format_int(catalog.item_count as i64),
                    format_int(catalog.relic_count as i64)
                )),
        );

    let mode_label = match mode {
        WikiSearchMode::Item => "Item",
        WikiSearchMode::Place => "Place",
        WikiSearchMode::Enemy => "Enemy",
    };

    let mut missing_icons = Vec::new();
    let mut results_panel = section_panel_with_icon(
        theme,
        nav_icon(catalog, NavEntry::Wiki, 16.0, theme.palette.primary),
        format!("{} — {mode_label} Search", i18n.t(MsgKey::WikiTitle)),
        Some(status_pill("Click row to inspect", theme.palette.muted)),
    );

    if result.query.trim().len() < 2 {
        // Quick-browse catalog preview when query is empty
        for (idx, item) in catalog.items.iter().take(35).enumerate() {
            let path_str = item.internal_path.as_str();
            let inspect_path = item.internal_path.clone();
            let inspect_item = item.clone();
            results_panel = results_panel.child(
                table_row_shell(idx, theme)
                    .id(format!("wiki-preview-{idx}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_inspector(
                            InspectorTarget::ItemDetail {
                                internal_path: inspect_path.clone(),
                                item: Some(inspect_item.clone()),
                            },
                            cx,
                        );
                    }))
                    .child(item_artwork(
                        catalog,
                        path_str,
                        &item.category,
                        30.0,
                        theme,
                        &mut missing_icons,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.name_en.clone()),
                    )
                    .child(status_pill(
                        item.category.clone(),
                        category_accent(&item.category, theme),
                    ))
                    .child(if item.vaulted {
                        status_pill("Vaulted", theme.semantic.badge_vaulted)
                    } else {
                        status_pill("Active", theme.palette.success)
                    }),
            );
        }
    } else if result.items.is_empty() && result.drops.is_empty() {
        results_panel = results_panel.child(empty_state(
            IconName::Search,
            "No Offline Matches",
            "Try a different item name, mission node, or enemy name.",
            theme,
        ));
    } else {
        for (idx, hit) in result.items.iter().take(80).enumerate() {
            let path_str = hit.internal_path.as_str();
            let inspect_path = hit.internal_path.clone();
            let inspect_item = catalog.lookup_item(path_str).cloned();
            results_panel = results_panel.child(
                table_row_shell(idx, theme)
                    .id(format!("wiki-hit-{idx}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_inspector(
                            InspectorTarget::ItemDetail {
                                internal_path: inspect_path.clone(),
                                item: inspect_item.clone(),
                            },
                            cx,
                        );
                    }))
                    .child(item_artwork(
                        catalog,
                        path_str,
                        &hit.category,
                        30.0,
                        theme,
                        &mut missing_icons,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(hit.name_en.clone()),
                    )
                    .child(status_pill(
                        hit.category.clone(),
                        category_accent(&hit.category, theme),
                    ))
                    .child(if hit.vaulted {
                        status_pill("Vaulted", theme.semantic.badge_vaulted)
                    } else {
                        div().into_any_element()
                    }),
            );
        }
        for (idx, drop) in result.drops.iter().take(80).enumerate() {
            results_panel = results_panel.child(
                table_row_shell(idx, theme)
                    .child(status_pill(drop.source_kind.clone(), theme.palette.accent))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(drop.item_name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(format!(
                                        "{}{}",
                                        drop.location,
                                        drop.rotation
                                            .as_deref()
                                            .map_or_else(String::new, |r| format!(" · Rot {r}"))
                                    )),
                            ),
                    )
                    .child(status_pill(
                        format!("{:.2}%", drop.chance * 100.0),
                        theme.palette.primary,
                    )),
            );
        }
    }

    let root = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(search_bar)
        .child(results_panel)
        .into_any_element();

    (root, missing_icons)
}
