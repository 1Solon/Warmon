//! Shared high-density GPUI UI primitives, countdown leaves, and unified Sheet inspector types.

use gpui::{AnyElement, Div, IntoElement, ParentElement, Styled, div, px};
use warmon_domain::{CatalogItem, CatalogRelic, InternalPath};

use crate::theme::{HexColor, WarMonTheme};

/// Format a future UTC millisecond timestamp relative to `now_epoch_sec` (`2h 14m 05s` or `Ended`).
pub fn format_countdown(expiry_ms: u64, now_epoch_sec: u64) -> String {
    let expiry_sec = expiry_ms / 1_000;
    if expiry_sec <= now_epoch_sec {
        return "Ended".to_owned();
    }
    let rem = expiry_sec - now_epoch_sec;
    let days = rem / 86_400;
    let hours = (rem % 86_400) / 3_600;
    let mins = (rem % 3_600) / 60;
    let secs = rem % 60;
    if days > 0 {
        format!("{days}d {hours:02}h {mins:02}m")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m {secs:02}s")
    } else {
        format!("{mins}m {secs:02}s")
    }
}

/// Unified right-hand slide-over inspector target (`ADR-0006` / `06-app-shell-theming-and-i18n.md §2`).
#[derive(Debug, Clone)]
pub enum InspectorTarget {
    ItemDetail {
        internal_path: InternalPath,
        item: Option<CatalogItem>,
    },
    RelicDetail {
        relic: CatalogRelic,
    },
    EnemyDetail {
        enemy_name: String,
        drops: Vec<(String, f64)>,
    },
    RivenDetail {
        item_oid: String,
        weapon_name: String,
    },
}

/// Styled section card container adhering to active `WarMonTheme`.
pub fn section_card(theme: &WarMonTheme, title: impl Into<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(8.0))
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.palette.border.to_gpui_rgb())
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.palette.primary.to_gpui_rgb())
                .child(title.into()),
        )
}

/// Compact pill badge with colored border/background tint.
pub fn pill_badge(label: impl Into<String>, color: HexColor, bg: HexColor) -> AnyElement {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(bg.to_gpui_rgb())
        .border_1()
        .border_color(color.to_gpui_rgb())
        .text_xs()
        .text_color(color.to_gpui_rgb())
        .child(label.into())
        .into_any_element()
}

/// Render the unified right-hand inspector sheet body for `InspectorTarget`.
pub fn render_inspector_body(target: &InspectorTarget, theme: &WarMonTheme) -> AnyElement {
    match target {
        InspectorTarget::ItemDetail {
            internal_path,
            item,
        } => {
            let title = item
                .as_ref()
                .map_or_else(|| internal_path.as_str().to_owned(), |i| i.name_en.clone());
            let category = item
                .as_ref()
                .map_or_else(|| "Item".to_owned(), |i| i.category.clone());
            let ducats = item
                .as_ref()
                .and_then(|i| i.ducats)
                .map_or_else(|| "—".to_owned(), |d| format!("{d} Ducats"));
            let vaulted = item.as_ref().is_some_and(|i| i.vaulted);

            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(pill_badge(
                            category,
                            theme.palette.accent,
                            theme.palette.elevated,
                        ))
                        .child(pill_badge(
                            ducats,
                            theme.semantic.currency_ducats,
                            theme.palette.elevated,
                        ))
                        .when(vaulted, |el| {
                            el.child(pill_badge(
                                "Vaulted",
                                theme.semantic.badge_vaulted,
                                theme.palette.elevated,
                            ))
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("Internal Path: {}", internal_path.as_str())),
                )
                .into_any_element()
        }
        InspectorTarget::RelicDetail { relic } => {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for rew in &relic.rewards {
                list = list.child(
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
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(format!("{} ({})", rew.reward_name, rew.rarity)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.semantic.currency_ducats.to_gpui_rgb())
                                .child(format!(
                                    "{:.1}% · {}",
                                    rew.chance_intact * 100.0,
                                    rew.ducats
                                        .map_or_else(|| "—".to_owned(), |d| format!("{d}d"))
                                )),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(relic.name_en.clone()),
                )
                .child(pill_badge(
                    if relic.vaulted { "Vaulted" } else { "Active" },
                    if relic.vaulted {
                        theme.semantic.badge_vaulted
                    } else {
                        theme.palette.success
                    },
                    theme.palette.elevated,
                ))
                .child(list)
                .into_any_element()
        }
        InspectorTarget::EnemyDetail { enemy_name, drops } => {
            let mut list = div().flex().flex_col().gap(px(4.0));
            for (name, chance) in drops {
                list = list.child(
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
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.accent.to_gpui_rgb())
                                .child(format!("{:.2}%", chance * 100.0)),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(enemy_name.clone()),
                )
                .child(list)
                .into_any_element()
        }
        InspectorTarget::RivenDetail {
            item_oid,
            weapon_name,
        } => div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .child(weapon_name.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(format!("Riven OID: {item_oid}")),
            )
            .into_any_element(),
    }
}

trait DivExt: Sized {
    fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self;
}

impl DivExt for Div {
    fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if condition { f(self) } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_formats_days_hours_minutes_and_ended() {
        assert_eq!(format_countdown(100_000, 100), "Ended");
        assert_eq!(format_countdown(165_000, 100), "1m 05s");
        assert_eq!(format_countdown(3_725_000, 0), "1h 02m 05s");
        assert_eq!(format_countdown(90_060_000, 0), "1d 01h 01m");
    }
}
