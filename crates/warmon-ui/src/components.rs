//! Shared high-density GPUI UI primitives, Lucide icon helpers, local item artwork thumbnails,
//! KPI cards, progress bars, countdown leaves, and unified right-hand Inspector Sheet.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage, UniformList,
    UniformListScrollHandle, div, img, px, svg,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{CatalogItem, CatalogRelic, InternalPath};

use crate::image_cache::WarMonImageCache;
pub use crate::primitives::{
    ButtonVariant, action_button, anchored_popover, artwork_bay, compact_action_button,
    currency_readout, dismiss_backdrop, empty_state_panel, filter_chip, ghost_tab, header_stat,
    header_stats_row, icon_button, popover_check_row, popover_header, popover_option_row,
    recessed_tile, responsive_grid_columns, subtle_tag, surface_card, toggle_row, toolbar_button,
    toolbar_row, view_header,
};
use crate::shell::ShellRoot;
use crate::theme::{HexColor, RADIUS_XS, WarMonTheme};

/// Render a crisp Lucide SVG vector icon from `gpui_kit::assets::AllAssets`.
pub fn ui_icon(name: IconName, size_px: f32, color: HexColor) -> AnyElement {
    tinted_svg(name.path(), size_px, color)
}

/// Render an embedded SVG asset with an explicit `text_color` so GPUI never defaults it to
/// transparent. All `warmon-ui` SVG rendering routes through this helper or `IconName` (`RenderOnce`).
pub fn tinted_svg(
    asset_path: impl Into<SharedString>,
    size_px: f32,
    color: HexColor,
) -> AnyElement {
    tinted_svg_sized(asset_path, size_px, size_px, color)
}

/// Render an embedded SVG asset with explicit width/height and `text_color`.
pub fn tinted_svg_sized(
    asset_path: impl Into<SharedString>,
    width_px: f32,
    height_px: f32,
    color: HexColor,
) -> AnyElement {
    svg()
        .path(asset_path)
        .flex_shrink_0()
        .w(px(width_px))
        .h(px(height_px))
        .text_color(color.to_gpui_rgb())
        .into_any_element()
}

/// Themed, draggable right-edge vertical scrollbar attached to any GPUI scroll handle.
pub fn vertical_scrollbar(
    scroll_handle: &(impl ScrollbarHandle + Clone),
    theme: &WarMonTheme,
    square: bool,
) -> Scrollbar {
    let radius = if square { px(0.0) } else { theme.radius_xs() };
    let track_bg = theme.bg_deep().with_alpha(0.55);
    let track_border = theme.hairline_border();
    let thumb_bg = theme.palette.muted.with_alpha(0.48);
    let thumb_hover = theme.palette.primary.with_alpha(0.75);
    let thumb_active = theme.palette.primary.to_hsla();

    Scrollbar::vertical(scroll_handle)
        .mode(ScrollbarMode::Always)
        .styles(move |styles| {
            styles
                .track(|s| s.width(px(10.0)).bg(track_bg).border_color(track_border))
                .track_hover(|s| s.width(px(10.0)).bg(track_bg).border_color(track_border))
                .track_active(|s| s.width(px(10.0)).bg(track_bg).border_color(track_border))
                .thumb(|s| {
                    s.width(px(6.0))
                        .inset(px(2.0))
                        .radius(radius)
                        .min_length(px(28.0))
                        .bg(thumb_bg)
                })
                .thumb_hover(|s| {
                    s.width(px(6.0))
                        .inset(px(2.0))
                        .radius(radius)
                        .min_length(px(28.0))
                        .bg(thumb_hover)
                })
                .thumb_active(|s| {
                    s.width(px(6.0))
                        .inset(px(2.0))
                        .radius(radius)
                        .min_length(px(28.0))
                        .bg(thumb_active)
                })
        })
}

/// Bounded viewport wrapping a virtualized `uniform_list` with a dedicated right-edge vertical
/// scrollbar and `14px` right clearance so the scrollbar never overlaps cards or buttons.
pub fn virtual_scroll_viewport(
    list: UniformList,
    scroll_handle: &UniformListScrollHandle,
    theme: &WarMonTheme,
    square: bool,
) -> Div {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(list.track_scroll(scroll_handle).size_full().pr(px(14.0)))
        .child(vertical_scrollbar(scroll_handle, theme, square))
}

/// Render an official cached Warframe game icon (`platinum`, `ducats`, `nav_foundry`, `relic_axi`,
/// `pol_madurai`, `world_cetus`, etc.) with automatic crisp Lucide fallback while hydrating.
pub fn game_icon(
    catalog: &CatalogState,
    key: &str,
    fallback: IconName,
    size_px: f32,
    fallback_color: HexColor,
) -> AnyElement {
    if let Some(path) = catalog.ui_icon_for(key) {
        return img(path.clone())
            .flex_shrink_0()
            .size(px(size_px))
            .object_fit(ObjectFit::Contain)
            .into_any_element();
    }
    ui_icon(fallback, size_px, fallback_color)
}

/// Map a Warframe relic era (`"Lith"`, `"Meso"`, `"Neo"`, `"Axi"`, `"Requiem"`, `"Omnia"`) to its UI icon key.
pub fn relic_era_icon_key(era: &str) -> &'static str {
    match era.to_ascii_lowercase().as_str() {
        "lith" => "relic_lith",
        "meso" => "relic_meso",
        "neo" => "relic_neo",
        "requiem" => "relic_requiem",
        "omnia" => "relic_omnia",
        _ => "relic_axi",
    }
}

/// Map a Warframe planetary cycle label to its official world icon key.
pub fn world_cycle_icon_key(label: &str) -> &'static str {
    let low = label.to_ascii_lowercase();
    if low.contains("cetus") || low.contains("eidolon") {
        "world_cetus"
    } else if low.contains("vallis") || low.contains("orb") {
        "world_vallis"
    } else if low.contains("cambion") || low.contains("deimos") {
        "world_cambion"
    } else if low.contains("duviri") {
        "world_duviri"
    } else {
        "world_earth"
    }
}

/// Map a Warframe polarity tag (`AP_ATTACK`, `madurai`, etc.) to its official polarity icon key.
pub fn polarity_icon_key(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "ap_attack" | "madurai" | "v" => Some("pol_madurai"),
        "ap_defense" | "vazarin" | "d" => Some("pol_vazarin"),
        "ap_tactic" | "naramon" | "-" => Some("pol_naramon"),
        "ap_power" | "zenurik" | "=" => Some("pol_zenurik"),
        "ap_ward" | "unairu" => Some("pol_unairu"),
        "ap_umbra" | "umbra" => Some("pol_umbra"),
        _ => None,
    }
}

/// True Mastery Rank summary computed from per-item capped Mastery XP (never unbounded affinity!).
#[derive(Debug, Clone)]
pub struct MasterySummary {
    pub rank: i32,
    pub label: String,
    pub total_mr_xp: i64,
    pub cur_floor: i64,
    pub next_ceil: i64,
    pub progress: f32,
    pub xp_needed: i64,
    pub mastered_count: usize,
}

pub fn is_6k_mastery_item(path: &str, category: &str) -> bool {
    matches!(category, "Warframe" | "Companion")
        || path.contains("/Powersuits/")
        || path.contains("/Sentinels/SentinelPowersuits/")
        || path.contains("/KubrowPet/")
        || path.contains("/CatbrowPet/")
        || path.contains("/MoaPet/")
        || path.contains("/ZanukaPet/")
        || path.contains("/InfestedPredator/")
        || path.contains("/Hoverboard/")
        || path.contains("/EntratiMech/")
}

pub fn equipment_rank_from_affinity(xp: i64, is_6k: bool) -> i32 {
    let divisor = if is_6k { 1_000.0 } else { 500.0 };
    ((xp.max(0) as f64 / divisor).sqrt().floor() as i32).clamp(0, 30)
}

pub fn mr_xp_threshold(rank: i32) -> i64 {
    let r = i64::from(rank.max(0));
    if r <= 30 {
        2_500 * r * r
    } else {
        2_250_000 + (r - 30) * 147_500
    }
}

pub fn compute_mastery_summary(inv: &InventoryState, catalog: &CatalogState) -> MasterySummary {
    let mut total_mr_xp = 0i64;
    let mut mastered_count = 0usize;
    for rec in &inv.mastery_xp {
        let item = catalog.lookup_item(rec.internal_path.as_str());
        let cat = item.map_or("", |i| i.category.as_str());
        let name = item.map_or("", |i| i.name_en.as_str());
        let max_rank = if warmon_domain::is_rank_40_item(
            rec.internal_path.as_str(),
            name,
            item.and_then(|i| i.max_rank),
        ) {
            40
        } else {
            30
        };
        let is_6k = is_6k_mastery_item(rec.internal_path.as_str(), cat);
        let rank = i64::from(warmon_domain::equipment_rank_from_affinity(
            rec.xp, is_6k, max_rank,
        ));
        let per_rank = if is_6k { 200 } else { 100 };
        total_mr_xp += rank * per_rank;
        if rank >= i64::from(max_rank) || (rec.mastered && max_rank == 30) {
            mastered_count += 1;
        }
    }
    if let Some(ref prof) = inv.personal_profile {
        total_mr_xp += prof.intrinsics.mastery_xp();
    } else if let Some(ref intr) = inv.mastery_extras.intrinsics {
        total_mr_xp += intr.mastery_xp();
    }
    let (calc_rank, _, _) = warmon_domain::mastery_rank_from_xp(total_mr_xp);
    let rank = inv
        .personal_profile
        .as_ref()
        .and_then(|p| p.mastery_rank)
        .or(inv.mastery_extras.player_level)
        .unwrap_or(calc_rank);
    let cur_floor = mr_xp_threshold(rank);
    let next_ceil = mr_xp_threshold(rank + 1);
    let reconciled_xp = total_mr_xp.max(cur_floor);
    let span = (next_ceil - cur_floor).max(1);
    let progress = ((reconciled_xp - cur_floor).max(0) as f32 / span as f32).clamp(0.0, 1.0);
    let xp_needed = (next_ceil - reconciled_xp).max(0);
    let label = warmon_domain::format_mastery_rank_label(rank);
    MasterySummary {
        rank,
        label,
        total_mr_xp: reconciled_xp,
        cur_floor,
        next_ceil,
        progress,
        xp_needed,
        mastered_count,
    }
}

/// Format an integer with thousands commas (`1245800` -> `"1,245,800"`).
pub fn format_int(n: i64) -> String {
    let neg = n < 0;
    let abs_str = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(abs_str.len() + abs_str.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = abs_str.len();
    for (idx, ch) in abs_str.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format a large number compactly (`1_250_000` -> `"1.25M"`, `42_800` -> `"42.8K"`).
pub fn format_compact(n: i64) -> String {
    let abs = n.unsigned_abs();
    let sign = if n < 0 { "-" } else { "" };
    if abs >= 1_000_000_000 {
        format!("{sign}{:.2}B", abs as f64 / 1_000_000_000.0)
    } else if abs >= 1_000_000 {
        format!("{sign}{:.2}M", abs as f64 / 1_000_000.0)
    } else if abs >= 10_000 {
        format!("{sign}{:.1}K", abs as f64 / 1_000.0)
    } else {
        format_int(n)
    }
}

/// Format a duration in seconds (`43200` -> `"12h 00m"`, `259200` -> `"3d 00h"`).
pub fn format_duration_sec(secs: i64) -> String {
    let s = secs.max(0) as u64;
    let days = s / 86_400;
    let hours = (s % 86_400) / 3_600;
    let mins = (s % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours:02}h")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins}m")
    }
}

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

/// Semantic accent color per Warframe item category.
pub fn category_accent(category: &str, theme: &WarMonTheme) -> HexColor {
    match category.to_ascii_lowercase().as_str() {
        "warframe" | "primepart" | "blueprint" => theme.palette.primary,
        "primary" | "secondary" | "melee" | "weapon" | "archgun" | "archmelee" | "equipment" => {
            theme.palette.accent
        }
        "mod" => theme.palette.warning,
        "arcane" => theme.semantic.presence_ingame,
        "relic" => theme.semantic.currency_plat,
        "resource" | "misc" => theme.palette.success,
        "pet" | "companion" | "sentinel" => theme.semantic.currency_aya,
        _ => theme.palette.muted,
    }
}

/// Unified detail modal target opened when clicking a card across any view.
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

/// Modal header title for a given `InspectorTarget`.
pub const fn inspector_modal_title(target: &InspectorTarget) -> &'static str {
    match target {
        InspectorTarget::ItemDetail { .. } => "Item Details",
        InspectorTarget::RelicDetail { .. } => "Relic Drop Table",
        InspectorTarget::EnemyDetail { .. } => "Enemy Drop Table",
        InspectorTarget::RivenDetail { .. } => "Riven Details",
    }
}

/// Sharp square soft-tinted status tag (`12%` tint fill + `28%` border + crisp foreground color).
pub fn status_pill(label: impl Into<String>, color: HexColor) -> AnyElement {
    subtle_tag(label, color, None)
}

/// Compact square tag badge (delegates to `subtle_tag`; `_bg` kept for backwards call-site compatibility).
pub fn pill_badge(label: impl Into<String>, color: HexColor, _bg: HexColor) -> AnyElement {
    subtle_tag(label, color, None)
}

/// Look up a cached local-disk icon path for `internal_path`, recording a hydration request in
/// `missing_icons` whenever the icon is not yet present on disk.
///
/// Route all `warmon-ui` catalog item-icon lookups through `resolve_item_icon` or `item_artwork`
/// so no view can render a placeholder without requesting hydration (`xtask check-deps` forbids
/// direct `CatalogState::local_icon_for` calls outside `components.rs`).
pub fn resolve_item_icon<'a>(
    catalog: &'a CatalogState,
    internal_path: &str,
    missing_icons: &mut Vec<String>,
) -> Option<&'a std::path::PathBuf> {
    if internal_path.is_empty() {
        return None;
    }
    if let Some(local_path) = catalog.local_icon_for(internal_path) {
        return Some(local_path);
    }
    missing_icons.push(internal_path.to_owned());
    None
}

/// Render a local-disk Warframe item thumbnail (or category-tinted monogram tile while hydrating),
/// pushing `internal_path` into `missing_icons` whenever the icon is not yet cached locally.
pub fn item_artwork(
    catalog: &CatalogState,
    internal_path: &str,
    category: &str,
    size_px: f32,
    theme: &WarMonTheme,
    missing_icons: &mut Vec<String>,
) -> AnyElement {
    let accent = category_accent(category, theme);
    if let Some(local_path) = resolve_item_icon(catalog, internal_path, missing_icons) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(size_px))
            .rounded(theme.radius_sm())
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .overflow_hidden()
            .child(
                img(local_path.clone())
                    .size(px((size_px - 6.0).max(16.0)))
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element();
    }

    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(size_px))
        .rounded(theme.radius_sm())
        .bg(accent.with_alpha(0.14))
        .border_1()
        .border_color(accent.with_alpha(0.30))
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(accent.to_gpui_rgb())
        .child(WarMonImageCache::fallback_glyph(category))
        .into_any_element()
}

/// High-contrast sharp square KPI metric tile accepting a custom Warframe game icon element.
pub fn kpi_card_with_icon(
    icon_el: AnyElement,
    label: impl Into<String>,
    value: impl Into<String>,
    sub: impl Into<String>,
    accent: HexColor,
    theme: &WarMonTheme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .flex_1()
        .min_w(px(175.0))
        .p(px(14.0))
        .rounded(theme.radius_md())
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .hover(|s| s.border_color(theme.strong_border()))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(label.into()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded(theme.radius_sm())
                        .bg(accent.with_alpha(0.12))
                        .border_1()
                        .border_color(accent.with_alpha(0.28))
                        .child(icon_el),
                ),
        )
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(value.into()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(sub.into()),
        )
}

/// High-contrast KPI metric tile with accent icon, bold tabular number, and muted sub-label.
pub fn kpi_card(
    icon: IconName,
    label: impl Into<String>,
    value: impl Into<String>,
    sub: impl Into<String>,
    accent: HexColor,
    theme: &WarMonTheme,
) -> Div {
    kpi_card_with_icon(
        ui_icon(icon, 14.0, accent),
        label,
        value,
        sub,
        accent,
        theme,
    )
}

/// Styled sharp square section panel accepting a custom Warframe game/nav icon element.
pub fn section_panel_with_icon(
    theme: &WarMonTheme,
    icon_el: AnyElement,
    title: impl Into<String>,
    right_slot: Option<AnyElement>,
) -> Div {
    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(14.0))
        .py(px(10.0))
        .bg(theme.bg_deep().with_alpha(0.55))
        .border_b_1()
        .border_color(theme.hairline_border())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(icon_el)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(title.into()),
                ),
        );
    if let Some(right) = right_slot {
        header = header.child(right);
    }

    div()
        .flex()
        .flex_col()
        .rounded(theme.radius_lg())
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .overflow_hidden()
        .child(header)
}

/// Styled sharp square section panel with crisp header bar, Lucide chrome icon, title, and optional right slot.
pub fn section_panel(
    theme: &WarMonTheme,
    icon: IconName,
    title: impl Into<String>,
    right_slot: Option<AnyElement>,
) -> Div {
    section_panel_with_icon(
        theme,
        ui_icon(icon, 15.0, theme.palette.primary),
        title,
        right_slot,
    )
}

/// Styled sharp square section card container adhering to active `WarMonTheme`.
pub fn section_card(theme: &WarMonTheme, title: impl Into<String>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(14.0))
        .rounded(theme.radius_md())
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border())
        .hover(|s| s.border_color(theme.strong_border()))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .pb(px(6.0))
                .border_b_1()
                .border_color(theme.hairline_border())
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.primary.to_gpui_rgb())
                        .child(title.into()),
                ),
        )
}

/// Sharp horizontal progress bar (`fraction` clamped to `0.0..=1.0`).
pub fn progress_bar(
    fraction: f32,
    fill_color: HexColor,
    track_color: HexColor,
    height_px: f32,
) -> AnyElement {
    let pct = fraction.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(height_px))
        .rounded(px(RADIUS_XS))
        .bg(track_color.to_gpui_rgb())
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(pct))
                .rounded(px(RADIUS_XS))
                .bg(fill_color.to_gpui_rgb()),
        )
        .into_any_element()
}

/// Clean centered sharp square empty state accepting a custom Warframe game/nav icon element.
pub fn empty_state_with_icon(
    icon_el: AnyElement,
    title: impl Into<String>,
    body: impl Into<String>,
    theme: &WarMonTheme,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .py(px(32.0))
        .px(px(20.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(42.0))
                .rounded(theme.radius_md())
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .child(icon_el),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(title.into()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(body.into()),
        )
        .into_any_element()
}

/// Clean centered sharp square empty state with a Lucide chrome icon.
pub fn empty_state(
    icon: IconName,
    title: impl Into<String>,
    body: impl Into<String>,
    theme: &WarMonTheme,
) -> AnyElement {
    empty_state_with_icon(ui_icon(icon, 20.0, theme.palette.muted), title, body, theme)
}

/// Zebra-striped dense table row container with hover highlight.
pub fn table_row_shell(index: usize, theme: &WarMonTheme) -> Div {
    let row_bg = if index.is_multiple_of(2) {
        theme.palette.surface.to_gpui_rgb()
    } else {
        theme.palette.background.with_alpha(0.45).into()
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(8.0))
        .bg(row_bg)
        .border_b_1()
        .border_color(theme.hairline_border())
        .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
}

/// Render the unified detail modal body for `InspectorTarget`.
pub fn render_inspector_body(
    target: &InspectorTarget,
    inv: &InventoryState,
    catalog: &CatalogState,
    theme: &WarMonTheme,
    missing_icons: &mut Vec<String>,
    _cx: &mut Context<ShellRoot>,
) -> AnyElement {
    match target {
        InspectorTarget::ItemDetail {
            internal_path,
            item,
        } => {
            let resolved = item
                .as_ref()
                .or_else(|| catalog.lookup_item(internal_path.as_str()));
            let title = resolved.map_or_else(
                || catalog.display_name_for(internal_path.as_str()),
                |i| i.name_en.clone(),
            );
            let category = resolved.map_or_else(|| "Item".to_owned(), |i| i.category.clone());
            let ducats = resolved.and_then(|i| i.ducats);
            let mastery_req = resolved.and_then(|i| i.mastery_req);
            let vaulted = resolved.is_some_and(|i| i.vaulted);
            let tradable = resolved.is_some_and(|i| i.tradable);
            let desc = resolved
                .and_then(|i| i.extra.get("description"))
                .and_then(serde_json::Value::as_str);
            let wfm_slug = resolved
                .and_then(|i| i.extra.get("wfm_slug"))
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned);

            let recipe = catalog
                .recipes
                .iter()
                .find(|r| r.result_path == *internal_path || r.recipe_path == *internal_path);

            let wiki_url = format!(
                "https://wiki.warframe.com/w/{}",
                title.trim().replace(' ', "_")
            );
            let wfm_url = wfm_slug
                .as_deref()
                .map(|s| format!("https://warframe.market/items/{s}"));

            let mut action_row = div().flex().flex_row().flex_wrap().gap(px(8.0)).child(
                action_button(
                    "inspector-open-wiki",
                    "Warframe Wiki",
                    Some(ui_icon(IconName::ExternalLink, 12.0, theme.palette.accent)),
                    ButtonVariant::Secondary,
                    theme,
                )
                .on_click(move |_, _, cx| {
                    cx.open_url(&wiki_url);
                }),
            );

            if let Some(url) = wfm_url {
                action_row = action_row.child(
                    action_button(
                        "inspector-open-wfm",
                        "warframe.market",
                        Some(ui_icon(IconName::Store, 12.0, theme.palette.primary)),
                        ButtonVariant::Primary,
                        theme,
                    )
                    .on_click(move |_, _, cx| {
                        cx.open_url(&url);
                    }),
                );
            }

            let mut col = div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(item_artwork(
                            catalog,
                            internal_path.as_str(),
                            &category,
                            56.0,
                            theme,
                            missing_icons,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .flex_1()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.palette.foreground.to_gpui_rgb())
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(status_pill(
                                            category.clone(),
                                            category_accent(&category, theme),
                                        ))
                                        .when(tradable, |el| {
                                            el.child(status_pill("Tradable", theme.palette.success))
                                        })
                                        .when(vaulted, |el| {
                                            el.child(status_pill(
                                                "Vaulted",
                                                theme.semantic.badge_vaulted,
                                            ))
                                        }),
                                ),
                        ),
                )
                .child(action_row);

            let mut meta_grid = div().flex().flex_row().flex_wrap().gap(px(8.0));
            if let Some(d) = ducats {
                meta_grid = meta_grid.child(status_pill(
                    format!("{d} Ducats"),
                    theme.semantic.currency_ducats,
                ));
            }
            if let Some(mr) = mastery_req
                && mr > 0
            {
                meta_grid = meta_grid.child(status_pill(
                    format!("MR {mr} Req"),
                    theme.semantic.badge_mastered,
                ));
            }
            if let Some(ref slug) = wfm_slug {
                meta_grid =
                    meta_grid.child(status_pill(format!("WFM: {slug}"), theme.palette.accent));
            }
            col = col.child(meta_grid);

            if let Some(d) = desc {
                col = col.child(
                    div()
                        .p(px(10.0))
                        .rounded(theme.radius_sm())
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_1()
                        .border_color(theme.hairline_border())
                        .text_xs()
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(d.to_owned()),
                );
            }

            if let Some(rec) = recipe {
                let mut owned_map: std::collections::HashMap<&str, i64> =
                    std::collections::HashMap::new();
                for h in &inv.holdings {
                    *owned_map.entry(h.internal_path.as_str()).or_insert(0) += h.quantity;
                }
                let pending_paths: std::collections::HashSet<&str> = inv
                    .pending_recipes
                    .iter()
                    .map(|p| p.internal_path.as_str())
                    .collect();

                let mut rec_box = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .rounded(theme.radius_sm())
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.primary.to_gpui_rgb())
                                    .child("Crafting Requirements"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(format!(
                                        "{} · {} cr",
                                        rec.build_time_sec
                                            .map_or_else(|| "—".to_owned(), format_duration_sec),
                                        format_int(rec.build_price.unwrap_or(0))
                                    )),
                            ),
                    );
                for ing in &rec.ingredients {
                    let ing_p = ing.ingredient_path.as_str();
                    let owned_qty = owned_map.get(ing_p).copied().unwrap_or(0);
                    let sub_rec = catalog
                        .recipes
                        .iter()
                        .find(|r| r.result_path == ing.ingredient_path);
                    let bp_qty = sub_rec
                        .and_then(|sr| owned_map.get(sr.recipe_path.as_str()).copied())
                        .unwrap_or(0);
                    let building = pending_paths.contains(ing_p)
                        || sub_rec
                            .is_some_and(|sr| pending_paths.contains(sr.recipe_path.as_str()));

                    let (badge_label, badge_color) = if owned_qty >= ing.count {
                        ("Owned", theme.palette.success)
                    } else if building {
                        ("Building", theme.palette.accent)
                    } else if bp_qty > 0 {
                        ("Blueprint", theme.palette.warning)
                    } else {
                        ("Missing", theme.palette.danger)
                    };

                    rec_box = rec_box.child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .gap(px(8.0))
                            .text_xs()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(catalog.display_name_for(ing_p)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div().text_color(theme.palette.muted.to_gpui_rgb()).child(
                                            format!(
                                                "{}/{}",
                                                format_int(owned_qty),
                                                format_int(ing.count)
                                            ),
                                        ),
                                    )
                                    .child(status_pill(badge_label, badge_color)),
                            ),
                    );
                }
                col = col.child(rec_box);
            }

            col.child(
                div()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(internal_path.as_str().to_owned()),
            )
            .into_any_element()
        }
        InspectorTarget::RelicDetail { relic } => {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for rew in &relic.rewards {
                let r_color = match rew.rarity.to_ascii_lowercase().as_str() {
                    "rare" => theme.semantic.rarity_rare,
                    "uncommon" => theme.semantic.rarity_uncommon,
                    _ => theme.semantic.rarity_common,
                };
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_stretch()
                        .rounded(theme.radius_sm())
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_1()
                        .border_color(theme.hairline_border())
                        .overflow_hidden()
                        .child(div().w(px(3.0)).flex_shrink_0().bg(r_color.to_gpui_rgb()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .p(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .items_center()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                                .child(rew.reward_name.clone()),
                                        )
                                        .child(status_pill(rew.rarity.clone(), r_color)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_between()
                                        .text_xs()
                                        .child(
                                            div()
                                                .text_color(theme.palette.muted.to_gpui_rgb())
                                                .child(format!(
                                                    "Intact {:.1}%",
                                                    rew.chance_intact * 100.0
                                                )),
                                        )
                                        .child(
                                            div()
                                                .text_color(
                                                    theme.semantic.currency_ducats.to_gpui_rgb(),
                                                )
                                                .child(rew.ducats.map_or_else(
                                                    || "—".to_owned(),
                                                    |d| format!("{d} Ducats"),
                                                )),
                                        ),
                                ),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(game_icon(
                            catalog,
                            relic_era_icon_key(&relic.tier),
                            IconName::Sparkles,
                            40.0,
                            theme.palette.primary,
                        ))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(relic.name_en.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(status_pill(
                            relic.tier.clone(),
                            theme.semantic.currency_plat,
                        ))
                        .child(status_pill(
                            if relic.vaulted { "Vaulted" } else { "Active" },
                            if relic.vaulted {
                                theme.semantic.badge_vaulted
                            } else {
                                theme.palette.success
                            },
                        )),
                )
                .child(list)
                .into_any_element()
        }
        InspectorTarget::EnemyDetail { enemy_name, drops } => {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (name, chance) in drops {
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .p(px(8.0))
                        .rounded(theme.radius_sm())
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_1()
                        .border_color(theme.hairline_border())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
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
                        .text_base()
                        .font_weight(FontWeight::BOLD)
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
                    .text_base()
                    .font_weight(FontWeight::BOLD)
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

pub trait DivExt: Sized {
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

    #[test]
    fn number_formatters_add_commas_and_compact_suffixes() {
        assert_eq!(format_int(0), "0");
        assert_eq!(format_int(1_245_800), "1,245,800");
        assert_eq!(format_int(-42_500), "-42,500");
        assert_eq!(format_compact(1_250_000), "1.25M");
        assert_eq!(format_compact(42_800), "42.8K");
        assert_eq!(format_compact(950), "950");
    }

    #[test]
    fn warframe_icon_key_helpers_cover_eras_cycles_and_polarities() {
        assert_eq!(relic_era_icon_key("Lith"), "relic_lith");
        assert_eq!(relic_era_icon_key("Meso"), "relic_meso");
        assert_eq!(relic_era_icon_key("Neo"), "relic_neo");
        assert_eq!(relic_era_icon_key("Axi"), "relic_axi");
        assert_eq!(relic_era_icon_key("Requiem"), "relic_requiem");
        assert_eq!(relic_era_icon_key("Omnia"), "relic_omnia");

        assert_eq!(world_cycle_icon_key("Cetus"), "world_cetus");
        assert_eq!(world_cycle_icon_key("Cetus / Earth"), "world_cetus");
        assert_eq!(world_cycle_icon_key("Orb Vallis"), "world_vallis");
        assert_eq!(world_cycle_icon_key("Cambion Drift"), "world_cambion");
        assert_eq!(world_cycle_icon_key("Duviri"), "world_duviri");
        assert_eq!(world_cycle_icon_key("Earth"), "world_earth");

        assert_eq!(polarity_icon_key("AP_ATTACK"), Some("pol_madurai"));
        assert_eq!(polarity_icon_key("vazarin"), Some("pol_vazarin"));
        assert_eq!(polarity_icon_key("unknown"), None);
    }

    #[test]
    fn resolve_item_icon_queues_only_non_empty_uncached_paths() {
        let mut catalog = CatalogState::default();
        let cached = std::path::PathBuf::from("/tmp/braton.png");
        catalog.icon_paths.insert(
            "/Lotus/Weapons/Tenno/Rifle/Rifle".to_owned(),
            cached.clone(),
        );

        let mut missing = Vec::new();
        assert_eq!(
            resolve_item_icon(&catalog, "/Lotus/Weapons/Tenno/Rifle/Rifle", &mut missing),
            Some(&cached)
        );
        assert_eq!(
            resolve_item_icon(
                &catalog,
                "/Lotus/Weapons/ClanTech/Bio/BioWeapon",
                &mut missing
            ),
            None
        );
        assert_eq!(resolve_item_icon(&catalog, "", &mut missing), None);
        assert_eq!(
            missing,
            vec!["/Lotus/Weapons/ClanTech/Bio/BioWeapon".to_owned()]
        );
    }
}
