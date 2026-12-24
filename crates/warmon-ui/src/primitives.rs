//! Canonical WarMon UI primitives (`Inventory` / `Mastery` sharp Orokin visual language).
//!
//! All views and shell chrome should compose from these primitives (and `components.rs`) rather
//! than hand-rolling headers, toolbars, tabs, buttons, chips, popovers, artwork bays, or tags.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Div, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Stateful, Styled, anchored, deferred, div, px,
};
use gpui_kit::assets::IconName;
use warmon_app::CatalogState;

use crate::components::{empty_state, game_icon, ui_icon};
use crate::theme::{HexColor, RADIUS_XS, WarMonTheme};

/// Visual tone for standard rectangular action buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Single-line `text_2xl` bold page header with an optional right-hand inline stat/action slot.
pub fn view_header(
    title: impl Into<String>,
    right_slot: Option<AnyElement>,
    theme: &WarMonTheme,
) -> Div {
    let mut header = div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(title.into()),
        );
    if let Some(right) = right_slot {
        header = header.child(right);
    }
    header
}

/// Horizontal container for calm right-hand header statistics (`header_stat`).
pub fn header_stats_row() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(22.0))
}

/// Calm inline header statistic: optional icon + stacked muted `text_xs` label & bold `text_lg` value.
pub fn header_stat(
    icon: Option<AnyElement>,
    label: impl Into<String>,
    value: impl Into<String>,
    value_color: HexColor,
    theme: &WarMonTheme,
) -> AnyElement {
    let mut row = div().flex().flex_row().items_center().gap(px(8.0));
    if let Some(ic) = icon {
        row = row.child(ic);
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(label.into()),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(value_color.to_gpui_rgb())
                    .child(value.into()),
            ),
    )
    .into_any_element()
}

/// Primary `36px` toolbar row with bottom `1px` quiet hairline divider.
pub fn toolbar_row(left: AnyElement, right: Option<AnyElement>, theme: &WarMonTheme) -> Div {
    let mut row = div()
        .w_full()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .pb(px(10.0))
        .border_b_1()
        .border_color(theme.hairline_border())
        .child(left);
    if let Some(r) = right {
        row = row.child(r);
    }
    row
}

/// Borderless square `36px` ghost tab used for view categories and route tabs.
pub fn ghost_tab(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    icon: Option<AnyElement>,
    active: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let active_bg = theme.palette.primary.with_alpha(0.16);
    let active_border = theme.strong_border();
    let transparent = theme.palette.background.with_alpha(0.0);
    let hover_bg = theme.bg_hover().to_gpui_rgb();

    let mut el = div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .h(px(36.0))
        .px(px(12.0))
        .rounded(theme.radius_md())
        .bg(if active { active_bg } else { transparent })
        .border_1()
        .border_color(if active { active_border } else { transparent })
        .hover(move |s| if active { s } else { s.bg(hover_bg) });

    if let Some(ic) = icon {
        el = el.child(div().opacity(if active { 1.0 } else { 0.90 }).child(ic));
    }
    el.child(
        div()
            .text_sm()
            .font_weight(if active {
                FontWeight::BOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                theme.palette.foreground.to_gpui_rgb()
            } else {
                theme.palette.muted.to_gpui_rgb()
            })
            .child(label.into()),
    )
}

/// Square `36px` toolbar button (`Filters`, `Sort`, `Account`, `Refresh`, etc.).
pub fn toolbar_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    leading_icon: Option<AnyElement>,
    trailing_icon: Option<AnyElement>,
    active: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let active_bg = theme.palette.primary.with_alpha(0.16);
    let active_border = theme.strong_border();
    let idle_bg = theme.bg_deep().to_hsla();
    let idle_border = theme.palette.border.to_hsla();
    let hover_bg = theme.bg_hover().to_gpui_rgb();

    let mut inner = div().flex().flex_row().items_center().gap(px(6.0));
    if let Some(lead) = leading_icon {
        inner = inner.child(lead);
    }
    inner = inner.child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.palette.foreground.to_gpui_rgb())
            .child(label.into()),
    );

    let mut btn = div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .h(px(36.0))
        .px(px(12.0))
        .rounded(theme.radius_md())
        .bg(if active { active_bg } else { idle_bg })
        .border_1()
        .border_color(if active { active_border } else { idle_border })
        .hover(move |s| s.bg(hover_bg))
        .child(inner);

    if let Some(trail) = trailing_icon {
        btn = btn.child(trail);
    }
    btn
}

/// Compact square `28px` filter/segmented chip for secondary filter strips.
pub fn filter_chip(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    icon: Option<AnyElement>,
    active: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let active_bg = theme.palette.primary.with_alpha(0.16);
    let active_border = theme.strong_border();
    let idle_bg = theme.bg_deep().to_hsla();
    let idle_border = theme.hairline_border();
    let hover_bg = theme.bg_hover().to_gpui_rgb();

    let mut chip = div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .h(px(28.0))
        .px(px(10.0))
        .rounded(theme.radius_sm())
        .bg(if active { active_bg } else { idle_bg })
        .border_1()
        .border_color(if active { active_border } else { idle_border })
        .hover(move |s| if active { s } else { s.bg(hover_bg) });

    if let Some(ic) = icon {
        chip = chip.child(ic);
    }
    chip.child(
        div()
            .text_xs()
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                theme.palette.foreground.to_gpui_rgb()
            } else {
                theme.palette.muted.to_gpui_rgb()
            })
            .child(label.into()),
    )
}

/// Standard `32px` rectangular action button with consistent hover states.
pub fn action_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    icon: Option<AnyElement>,
    variant: ButtonVariant,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    styled_action_button(id, label, icon, variant, 32.0, 12.0, theme)
}

/// Compact `24px` rectangular inline action button (card actions, popover reset, drawer actions).
pub fn compact_action_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    icon: Option<AnyElement>,
    variant: ButtonVariant,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    styled_action_button(id, label, icon, variant, 24.0, 8.0, theme)
}

fn styled_action_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    icon: Option<AnyElement>,
    variant: ButtonVariant,
    height_px: f32,
    pad_x: f32,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let (bg, border, fg, hover_bg, hover_border) = match variant {
        ButtonVariant::Primary => (
            theme.palette.primary.with_alpha(0.14),
            theme.strong_border(),
            theme.palette.primary,
            theme.palette.primary.with_alpha(0.24),
            theme.palette.primary.to_hsla(),
        ),
        ButtonVariant::Secondary => (
            theme.bg_deep().to_hsla(),
            theme.palette.border.to_hsla(),
            theme.palette.foreground,
            theme.bg_hover().to_hsla(),
            theme.strong_border(),
        ),
        ButtonVariant::Ghost => (
            theme.palette.background.with_alpha(0.0),
            theme.palette.background.with_alpha(0.0),
            theme.palette.muted,
            theme.bg_hover().to_hsla(),
            theme.hairline_border(),
        ),
        ButtonVariant::Danger => (
            theme.palette.danger.with_alpha(0.10),
            theme.palette.danger.with_alpha(0.42),
            theme.palette.danger,
            theme.palette.danger.with_alpha(0.20),
            theme.palette.danger.to_hsla(),
        ),
    };

    let radius = if height_px <= 26.0 {
        theme.radius_sm()
    } else {
        theme.radius_md()
    };

    let mut btn = div()
        .id(id)
        .cursor_pointer()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(pad_x))
        .rounded(radius)
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg).border_color(hover_border));

    if let Some(ic) = icon {
        btn = btn.child(ic);
    }
    btn.child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg.to_gpui_rgb())
            .child(label.into()),
    )
}

/// Square icon-only button (`Close`, `Clear`, `Favorite`, `Edit`, etc.) with guaranteed hover.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    icon_size: f32,
    box_size: f32,
    color: HexColor,
    bordered: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let hover_bg = theme.bg_hover().to_gpui_rgb();
    let strong = theme.strong_border();
    div()
        .id(id)
        .cursor_pointer()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .size(px(box_size))
        .rounded(theme.radius_sm())
        .when(bordered, |d| {
            d.bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
        })
        .hover(move |s| {
            let s = s.bg(hover_bg);
            if bordered { s.border_color(strong) } else { s }
        })
        .child(ui_icon(icon, icon_size, color))
}

/// Sharp square subtle metadata tag (`12%` fill + `28%` border + optional leading icon).
pub fn subtle_tag(
    label: impl Into<String>,
    color: HexColor,
    icon: Option<AnyElement>,
) -> AnyElement {
    let mut tag = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(RADIUS_XS))
        .bg(color.with_alpha(0.12))
        .border_1()
        .border_color(color.with_alpha(0.28));
    if let Some(ic) = icon {
        tag = tag.child(ic);
    }
    tag.child(
        div()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(color.to_gpui_rgb())
            .child(label.into()),
    )
    .into_any_element()
}

/// Full-bleed recessed `bg_deep` left artwork bay with hairline right border and optional badge.
pub fn artwork_bay(
    content: AnyElement,
    width_px: f32,
    badge: Option<String>,
    theme: &WarMonTheme,
) -> Div {
    let mut bay = div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(width_px))
        .h_full()
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_r_1()
        .border_color(theme.hairline_border())
        .overflow_hidden()
        .child(content);

    if let Some(label) = badge {
        bay = bay.child(
            div()
                .absolute()
                .bottom(px(0.0))
                .right(px(0.0))
                .px(px(6.0))
                .py(px(1.0))
                .rounded_tl(theme.radius_xs())
                .bg(theme.palette.background.with_alpha(0.90))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(label),
        );
    }
    bay
}

/// Clean inline currency amount + official Warframe currency icon without nested boxes.
pub fn currency_readout(
    catalog: &CatalogState,
    icon_key: &str,
    fallback: IconName,
    amount: impl Into<String>,
    value_color: HexColor,
    icon_color: HexColor,
    icon_size: f32,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(value_color.to_gpui_rgb())
                .child(amount.into()),
        )
        .child(game_icon(
            catalog, icon_key, fallback, icon_size, icon_color,
        ))
        .into_any_element()
}

/// Standard subtly rounded `surface` card container with `1px` quiet hairline border and hover highlight.
pub fn surface_card(theme: &WarMonTheme) -> Div {
    let strong = theme.strong_border();
    div()
        .rounded(theme.radius_md())
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .hover(move |s| s.border_color(strong))
}

/// Recessed `bg_deep` tile container for sub-cards nested inside a `section_panel`.
pub fn recessed_tile(theme: &WarMonTheme) -> Div {
    let strong = theme.strong_border();
    div()
        .rounded(theme.radius_sm())
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .hover(move |s| s.border_color(strong))
}

/// Standalone empty-state panel (`surface` + `hairline_border()` wrapping `empty_state`).
pub fn empty_state_panel(
    icon: IconName,
    title: impl Into<String>,
    body: impl Into<String>,
    theme: &WarMonTheme,
) -> AnyElement {
    div()
        .w_full()
        .rounded(theme.radius_lg())
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .child(empty_state(icon, title, body, theme))
        .into_any_element()
}

/// Floating `TopRight`-anchored popover shell with `deferred(..., priority(20))`, `occlude()`,
/// and mouse-down click containment (`docs/GPUI_PATTERNS.md §3`).
pub fn anchored_popover(
    id: impl Into<ElementId>,
    width_px: f32,
    content: Div,
    theme: &WarMonTheme,
) -> AnyElement {
    let panel = content
        .id(id)
        .w(px(width_px))
        .flex()
        .flex_col()
        .rounded(theme.radius_lg())
        .overflow_hidden()
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.strong_border())
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    div()
        .absolute()
        .top_full()
        .right_0()
        .mt(px(4.0))
        .child(
            deferred(
                anchored()
                    .anchor(Anchor::TopRight)
                    .snap_to_window_with_margin(px(12.0))
                    .child(panel),
            )
            .priority(20),
        )
        .into_any_element()
}

/// Standard header strip inside an `anchored_popover`.
pub fn popover_header(
    title: impl Into<String>,
    right_slot: Option<AnyElement>,
    theme: &WarMonTheme,
) -> Div {
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .py(px(8.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_b_1()
        .border_color(theme.palette.border.to_gpui_rgb())
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(title.into()),
        );
    if let Some(right) = right_slot {
        header = header.child(right);
    }
    header
}

/// Multi-select checkbox row inside a `Filters` popover.
pub fn popover_check_row(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    active: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let active_bg = theme.palette.primary.with_alpha(0.16);
    let hover_bg = theme.bg_hover().to_gpui_rgb();

    div()
        .id(id)
        .cursor_pointer()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(7.0))
        .bg(if active {
            active_bg
        } else {
            theme.palette.surface.to_hsla()
        })
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    theme.palette.foreground.to_gpui_rgb()
                } else {
                    theme.palette.muted.to_gpui_rgb()
                })
                .child(label.into()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .rounded(theme.radius_xs())
                .bg(if active {
                    theme.palette.primary.with_alpha(0.22)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.palette.primary.to_hsla()
                } else {
                    theme.palette.border.to_hsla()
                })
                .children(active.then(|| ui_icon(IconName::Check, 11.0, theme.palette.primary))),
        )
}

/// Single-select option row inside a `Sort` or `Filter` popover.
pub fn popover_option_row(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    active: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let active_bg = theme.palette.primary.with_alpha(0.16);
    let hover_bg = theme.bg_hover().to_gpui_rgb();

    div()
        .id(id)
        .cursor_pointer()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(10.0))
        .py(px(7.0))
        .bg(if active {
            active_bg
        } else {
            theme.palette.surface.to_hsla()
        })
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    theme.palette.foreground.to_gpui_rgb()
                } else {
                    theme.palette.muted.to_gpui_rgb()
                })
                .child(label.into()),
        )
        .children(active.then(|| ui_icon(IconName::Check, 12.0, theme.palette.primary)))
}

/// Transparent root click-catcher placed at the end of a view's `.relative()` root to dismiss
/// open popovers on any outside click without activating cards behind it.
pub fn dismiss_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).absolute().inset_0().occlude()
}

/// Settings / preference toggle row with a sharp square switch indicator.
pub fn toggle_row(
    id: impl Into<ElementId>,
    title: impl Into<String>,
    subtitle: impl Into<String>,
    enabled: bool,
    show_bottom_border: bool,
    theme: &WarMonTheme,
) -> Stateful<Div> {
    let hover_bg = theme.bg_hover().to_gpui_rgb();
    let track_bg = if enabled {
        theme.palette.primary.with_alpha(0.24)
    } else {
        theme.bg_deep().to_hsla()
    };
    let track_border = if enabled {
        theme.strong_border()
    } else {
        theme.hairline_border()
    };
    let knob_bg = if enabled {
        theme.palette.primary.to_gpui_rgb()
    } else {
        theme.palette.muted.to_gpui_rgb()
    };

    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .px(px(14.0))
        .py(px(10.0))
        .when(show_bottom_border, |d| {
            d.border_b_1().border_color(theme.hairline_border())
        })
        .hover(move |s| s.bg(hover_bg))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(subtitle.into()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .w(px(36.0))
                .h(px(18.0))
                .p(px(2.0))
                .rounded(theme.radius_sm())
                .bg(track_bg)
                .border_1()
                .border_color(track_border)
                .when(enabled, Styled::justify_end)
                .when(!enabled, Styled::justify_start)
                .child(div().size(px(12.0)).rounded(theme.radius_xs()).bg(knob_bg)),
        )
}

/// Compute a responsive CSS Grid column count (`1..=max_cols`) from available content width.
pub fn responsive_grid_columns(content_width_px: f32, min_card_px: f32, max_cols: u16) -> u16 {
    let safe_min = min_card_px.max(120.0);
    let cols = (content_width_px / safe_min).floor() as u16;
    cols.clamp(1, max_cols.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responsive_grid_columns_clamps_smoothly() {
        assert_eq!(responsive_grid_columns(200.0, 320.0, 6), 1);
        assert_eq!(responsive_grid_columns(960.0, 320.0, 6), 3);
        assert_eq!(responsive_grid_columns(2400.0, 320.0, 4), 4);
        assert_eq!(responsive_grid_columns(1200.0, 0.0, 5), 5);
    }
}
