//! 10-tab `Inventory` view (with Embedded `Resources`, Value Strip, 8-rule `Safe-to-Sell` badges,
//! `Full Sets` / `Incomplete Sets`, and `Pets` genetics) (`09-views-progression.md §1`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{SafeToSellItemInput, SafeToSellRules, evaluate_safe_to_sell};

use crate::components::{pill_badge, section_card};
use crate::i18n::{I18n, MsgKey};
use crate::theme::WarMonTheme;

pub const INVENTORY_TABS: [&str; 10] = [
    "Everything",
    "All Parts",
    "Relics",
    "Mods",
    "Arcanes",
    "Full Sets",
    "Equipment",
    "Pets",
    "Resources",
    "Misc",
];

pub fn render_inventory_view(
    inv: &InventoryState,
    _catalog: &CatalogState,
    theme: &WarMonTheme,
    i18n: &I18n,
) -> AnyElement {
    let mut tabs_bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
    for tab in INVENTORY_TABS {
        tabs_bar = tabs_bar.child(pill_badge(tab, theme.palette.muted, theme.palette.elevated));
    }

    let value_strip = section_card(theme, "Portfolio Value Strip (Prime / All Tradables)").child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(12.0))
            .child(pill_badge(
                format!("{}p", inv.currencies.platinum),
                theme.semantic.currency_plat,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{} Ducats", inv.currencies.ducats),
                theme.semantic.currency_ducats,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{} Credits", inv.currencies.regular_credits),
                theme.semantic.currency_credits,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{} Endo", inv.currencies.endo),
                theme.semantic.currency_endo,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("{} Vitus", inv.currencies.vitus_essence),
                theme.semantic.currency_vitus,
                theme.palette.elevated,
            )),
    );

    let mut list = section_card(theme, format!("Holdings ({} entries)", inv.holdings.len()));
    if inv.holdings.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(i18n.t(MsgKey::InventoryEmptyBody).to_owned()),
        );
    } else {
        let rules = SafeToSellRules::default();
        for h in inv.holdings.iter().take(40) {
            let eval = evaluate_safe_to_sell(
                &rules,
                &SafeToSellItemInput {
                    owned_total: h.quantity,
                    equipped_count: i64::from(h.equipped),
                    leveled_count: if h.mod_rank > 0 { h.quantity } else { 0 },
                    ..Default::default()
                },
            );
            let sell_str = eval.sellable.to_string();
            let badge = if eval.sellable > 0 {
                pill_badge(
                    i18n.tf(MsgKey::InventorySafeCount, &[("count", &sell_str)]),
                    theme.palette.success,
                    theme.palette.surface,
                )
            } else {
                pill_badge(
                    i18n.t(MsgKey::InventoryReserved),
                    theme.palette.warning,
                    theme.palette.surface,
                )
            };
            let display_name = h
                .internal_path
                .as_str()
                .rsplit('/')
                .next()
                .unwrap_or(h.internal_path.as_str())
                .to_owned();
            list = list.child(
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
                            .text_xs()
                            .child(format!("{display_name} × {} [{}]", h.quantity, h.category)),
                    )
                    .child(badge),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(tabs_bar)
        .child(value_strip)
        .child(list)
        .into_any_element()
}
