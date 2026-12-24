//! Native WarMon `Mastery` view matching `Inventory`'s calm, sharp-square visual language:
//! - Single-line `Inventory`-style header (`Mastery` title left; MR rank + slim gold progress
//!   bar, mastered count, and an on-demand `Account` breakdown popover on the right).
//! - One unified `36px` toolbar row with borderless ghost tabs (`Next Up`, `Collection`,
//!   `Incarnon`), WarMon's square Search input, collapsible `Filters` popover, and a
//!   `Tier` / `Sort` dropdown matching `Inventory`'s toolbar geometry.
//! - Default `Next Up` tab lists the easiest mastery targets first (`World`, `Ready to level`,
//!   `Craftable`, `From your relics`, `Cheapest on Market`, `Unpriced tradables`) using clean
//!   `56px` sharp rows with recessed artwork bays, concrete next-step copy, and subtle
//!   crafting-ingredient warnings.

use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, ScrollStrategy, StatefulInteractiveElement, Styled, StyledImage, div, img, px,
    uniform_list,
};
use gpui_kit::assets::IconName;
use warmon_app::{AppCommand, CatalogState, ConfigState, InventoryState, MarketState, WorldState};
use warmon_domain::{
    ArchonShardColor, ComponentOwnershipState, FoundryStatus, IncarnonKind, IncarnonStatus,
    InventorySource, MasteryCategory, MasteryItemEntry, MasteryProjection, MasteryProjectionInput,
    MasteryRoadmapTier, MasteryStatus, NavEntry, RoadmapAccessKind, RoadmapEntry,
    compute_mastery_projection, format_mastery_rank_label,
};

use crate::components::{
    ButtonVariant, InspectorTarget, action_button, anchored_popover,
    artwork_bay as base_artwork_bay, category_accent, compact_action_button, dismiss_backdrop,
    empty_state, format_compact, format_int, game_icon, ghost_tab, header_stat, header_stats_row,
    popover_check_row, popover_header, popover_option_row, progress_bar, resolve_item_icon,
    responsive_grid_columns, subtle_tag, toolbar_button, toolbar_row, ui_icon, vertical_scrollbar,
    view_header, virtual_scroll_viewport,
};
use crate::i18n::{I18n, MsgKey};
use crate::image_cache::WarMonImageCache;
use crate::nav::nav_icon;
use crate::router::{Route, SettingsCategory};
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::{CollectionCategoryTab, MasteryViewState};

fn shard_color_hex(color: Option<ArchonShardColor>, theme: &WarMonTheme) -> HexColor {
    match color {
        Some(ArchonShardColor::Crimson) => theme.palette.danger,
        Some(ArchonShardColor::Amber) => theme.palette.warning,
        Some(ArchonShardColor::Azure) => theme.palette.accent,
        Some(ArchonShardColor::Emerald) => theme.palette.success,
        Some(ArchonShardColor::Topaz) => theme.palette.primary,
        Some(ArchonShardColor::Violet) => theme.semantic.rarity_rare,
        None => theme.palette.muted,
    }
}

fn format_age_short(synced_at_ms: i64, now_sec: u64) -> String {
    let now_ms = (now_sec as i64).saturating_mul(1_000);
    let diff_sec = (now_ms.saturating_sub(synced_at_ms) / 1_000).max(0);
    if diff_sec < 60 {
        "just now".to_owned()
    } else if diff_sec < 3_600 {
        format!("{}m ago", diff_sec / 60)
    } else if diff_sec < 86_400 {
        format!("{}h ago", diff_sec / 3_600)
    } else {
        format!("{}d ago", diff_sec / 86_400)
    }
}

/// Recessed left artwork bay backed by `components::artwork_bay`, recording any missing icon
/// into `missing_icons` so callers never forget hydration.
#[allow(clippy::too_many_arguments)]
fn artwork_bay(
    catalog: &Arc<CatalogState>,
    path: &str,
    category_label: &str,
    bay_width: f32,
    img_size: f32,
    badge: Option<String>,
    theme: &WarMonTheme,
    missing_icons: &mut Vec<String>,
) -> AnyElement {
    let art_el: AnyElement = if let Some(local) = resolve_item_icon(catalog, path, missing_icons) {
        img(local.clone())
            .size(px(img_size))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        let accent = category_accent(category_label, theme);
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(img_size.min(34.0)))
            .rounded(theme.radius_sm())
            .bg(accent.with_alpha(0.10))
            .border_1()
            .border_color(accent.with_alpha(0.24))
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(accent.to_gpui_rgb())
            .child(WarMonImageCache::fallback_glyph(category_label))
            .into_any_element()
    };

    base_artwork_bay(art_el, bay_width, badge, theme).into_any_element()
}

/// Quiet compact part-ownership indicator (small pips, muted tones — no neon squares).
fn render_part_pips(
    components: &[warmon_domain::MasteryComponentEntry],
    theme: &WarMonTheme,
) -> AnyElement {
    let owned = components
        .iter()
        .filter(|c| c.state == ComponentOwnershipState::Owned)
        .count();
    let total = components.len();
    let mut dots = div().flex().flex_row().items_center().gap(px(3.0));
    for comp in components.iter().take(6) {
        let fill = match comp.state {
            ComponentOwnershipState::Owned => theme.palette.primary.with_alpha(0.85),
            ComponentOwnershipState::Building | ComponentOwnershipState::Blueprint => {
                theme.palette.primary.with_alpha(0.35)
            }
            ComponentOwnershipState::Missing => theme.palette.border.with_alpha(0.55),
        };
        dots = dots.child(
            div()
                .w(px(7.0))
                .h(px(4.0))
                .rounded(theme.radius_pip())
                .bg(fill),
        );
    }
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0()
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(format!("{owned}/{total}")),
        )
        .child(dots)
        .into_any_element()
}

fn action_verb_for_roadmap(entry: &RoadmapEntry) -> String {
    match entry.access {
        RoadmapAccessKind::Easy(MasteryRoadmapTier::Claimable) => {
            "Claim in Foundry, ready to level".to_owned()
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::ReadyToGild) => {
            "Gild at vendor (Rank 30 ungilded)".to_owned()
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40) => {
            if entry.max_rank >= 40 && entry.rank >= 30 {
                format!("Forma and level ({}/40)", entry.rank)
            } else {
                format!("Equip and level ({}/{})", entry.rank, entry.max_rank)
            }
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::Building) => "Building in Foundry".to_owned(),
        RoadmapAccessKind::Easy(MasteryRoadmapTier::Buildable) => {
            "Ready to craft in Foundry".to_owned()
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::PartsBuilding) => {
            format!(
                "Parts building in Foundry ({}/{})",
                entry.parts_owned, entry.parts_total
            )
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::CraftParts) => {
            format!(
                "Craft held blueprints ({}/{})",
                entry.parts_owned, entry.parts_total
            )
        }
        RoadmapAccessKind::Easy(MasteryRoadmapTier::MarketCreditBp)
        | RoadmapAccessKind::StarChart
        | RoadmapAccessKind::Intrinsic
        | RoadmapAccessKind::Relics
        | RoadmapAccessKind::Platinum => entry.detail_subtitle.clone(),
    }
}

pub(crate) fn count_ready_pending_recipes(
    pending: &[warmon_domain::PendingRecipe],
    now_ms: i64,
) -> usize {
    pending
        .iter()
        .filter(|p| p.completion_at_ms <= now_ms)
        .count()
}

fn dispatch_save_prefs(this: &ShellRoot) {
    this.dispatch(AppCommand::SaveMasteryUiPrefs(
        this.view_states.mastery.to_prefs(),
    ));
}

#[derive(Debug, Clone)]
enum TriageRow {
    Header {
        title: String,
        count: usize,
        right_summary: String,
    },
    Item {
        entry: Box<RoadmapEntry>,
    },
}

#[allow(clippy::too_many_arguments)]
pub fn render_mastery_view(
    inv: &Arc<InventoryState>,
    catalog: &Arc<CatalogState>,
    market: &Arc<MarketState>,
    world: &Arc<WorldState>,
    cfg: &Arc<ConfigState>,
    view_state: &mut MasteryViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    now_ms: i64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    if !view_state.prefs_hydrated {
        view_state.prefs_hydrated = true;
        view_state.active_tab = match inv.mastery_prefs.active_tab {
            1 => 1,
            2 | 4 => 2,
            _ => 0,
        };
        view_state.roadmap_mode = inv.mastery_prefs.roadmap_mode.min(5);
        view_state.squad_size = inv.mastery_prefs.squad_size.clamp(1, 4);
        view_state.breakdown_expanded = inv.mastery_prefs.breakdown_expanded;
        view_state.archon_expanded = inv.mastery_prefs.archon_expanded;
        view_state.hide_mr_locked = inv.mastery_prefs.hide_mr_locked;
    }

    let hide_founder = cfg.config.hide_founder_mastery_items;
    let circuit_incarnons: &[String] = world
        .snapshot
        .circuit
        .as_ref()
        .map_or(&[], |c| c.steel_path_incarnons.as_slice());

    let circuit_hash = {
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        circuit_incarnons.hash(&mut h);
        h.finish()
    };
    let now_sec = (now_ms.max(0) as u64) / 1_000;
    let ready_pending_count = count_ready_pending_recipes(&inv.pending_recipes, now_ms);

    let cache_key = (
        Arc::as_ptr(inv) as usize,
        Arc::as_ptr(&catalog.items) as usize,
        Arc::as_ptr(&catalog.recipes) as usize,
        Arc::as_ptr(&catalog.relics) as usize,
        Arc::as_ptr(&market.price_snapshots) as usize,
        circuit_hash,
        ready_pending_count,
        hide_founder,
        view_state.squad_size,
    );

    if view_state.cache.key != cache_key {
        let proj = compute_mastery_projection(&MasteryProjectionInput {
            catalog_items: &catalog.items,
            catalog_recipes: &catalog.recipes,
            catalog_relics: &catalog.relics,
            holdings: &inv.holdings,
            pending_recipes: &inv.pending_recipes,
            mastery_xp: &inv.mastery_xp,
            owned_credits: inv.currencies.regular_credits,
            personal_profile: inv.personal_profile.as_ref(),
            inventory_extras: &inv.mastery_extras,
            circuit_incarnons,
            price_for_slug: |slug| market.primary_plat_for(slug, -1, ""),
            mastery_plan_pins: &inv.mastery_plan_pins,
            mastery_plan_keep_mastered: &inv.mastery_plan_keep_mastered,
            hide_founder,
            squad_size: view_state.squad_size,
            now_ms,
        });
        view_state.cache.key = cache_key;
        view_state.cache.projection = Arc::new(proj);
    }

    let proj = Arc::clone(&view_state.cache.projection);

    let has_inventory = cfg.config.inventory_source != InventorySource::None
        || !inv.holdings.is_empty()
        || !inv.mastery_xp.is_empty();

    // 1. Clean `Inventory`-style Header Row
    let header_row = render_header(inv, &proj, view_state, now_sec, theme, i18n, cx);

    // 2. Unified Single Primary Toolbar Row (Ghost Tabs + Search + Filters + Tier/Sort)
    let primary_toolbar = render_primary_toolbar(
        &proj,
        catalog,
        market,
        view_state,
        search_slot,
        theme,
        i18n,
        cx,
    );

    // 3. Active Tab Content
    let (body_el, missing_icons): (AnyElement, Vec<String>) = match view_state.active_tab {
        0 => (
            render_next_up_body(&proj, catalog, has_inventory, view_state, theme, i18n, cx),
            Vec::new(),
        ),
        1 => (
            render_collection_body(
                &proj,
                catalog,
                view_state,
                content_width_px,
                theme,
                i18n,
                cx,
            ),
            Vec::new(),
        ),
        _ => render_incarnon_body(
            &proj,
            catalog,
            world,
            view_state,
            content_width_px,
            theme,
            cx,
        ),
    };

    let mut root = div()
        .relative()
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(header_row)
        .child(primary_toolbar)
        .child(body_el);

    if view_state.details_open || view_state.filters_open || view_state.sort_menu_open {
        root = root.child(dismiss_backdrop("mastery-overlay-backdrop").on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.view_states.mastery.details_open = false;
                this.view_states.mastery.filters_open = false;
                this.view_states.mastery.sort_menu_open = false;
                cx.notify();
            }),
        ));
    }

    (root.into_any_element(), missing_icons)
}

// ============================================================================
// Header (Inventory-style: bold title left, calm stats + Account popover right)
// ============================================================================

fn render_header(
    inv: &Arc<InventoryState>,
    proj: &Arc<MasteryProjection>,
    view_state: &MasteryViewState,
    now_sec: u64,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let s = &proj.summary;
    let rm = &proj.roadmap;
    let next_label = format_mastery_rank_label(s.rank + 1);
    let subtle_border = theme.palette.border.to_hsla();

    // Compact inline MR progress (monochrome gold bar, zero rainbow segments).
    let mr_stat = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            img("nav/mastery.png")
                .flex_shrink_0()
                .size(px(28.0))
                .object_fit(ObjectFit::Contain),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_baseline()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(s.rank_label.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(format!("{} XP to {next_label}", format_int(s.xp_needed))),
                        ),
                )
                .child(div().w(px(160.0)).child(progress_bar(
                    s.progress,
                    theme.palette.primary,
                    theme.bg_deep(),
                    3.0,
                ))),
        );

    let mastered_stat = header_stat(
        None,
        "Mastered",
        format!("{} / {}", s.mastered_count, s.total_count),
        theme.palette.foreground,
        theme,
    );

    let ready_stat = header_stat(
        None,
        "Ready XP",
        format!("+{}", format_compact(rm.easy_xp)),
        theme.palette.primary,
        theme,
    );

    // On-demand Account breakdown popover (Star Chart, Intrinsics, Helminth, Archon Shards, Profile Sync).
    let details_btn = toolbar_button(
        "mastery-details-btn",
        "Account",
        None,
        Some(ui_icon(IconName::ChevronDown, 13.0, theme.palette.muted)),
        view_state.details_open,
        theme,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.mastery.details_open = !this.view_states.mastery.details_open;
        if this.view_states.mastery.details_open {
            this.view_states.mastery.filters_open = false;
            this.view_states.mastery.sort_menu_open = false;
        }
        cx.notify();
    }));

    let mut details_anchor = div().relative().child(details_btn);
    if view_state.details_open {
        let sc = &s.star_chart;
        let intr = &s.intrinsics;
        let sync_status = if s.profile_authoritative
            && let Some(ts) = s.profile_synced_at_ms
        {
            format!("Profile synced {}", format_age_short(ts, now_sec))
        } else if let Some(ref err) = inv.profile_last_error {
            format!("Profile error: {err}")
        } else {
            "Using local inventory (profile unsynced)".to_owned()
        };

        let stat_line = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(5.0))
                .text_xs()
                .child(
                    div()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(label),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(value),
                )
        };

        let refresh_profile_btn = compact_action_button(
            "mastery-popover-refresh-profile",
            if inv.profile_refreshing {
                "Syncing..."
            } else {
                "Sync Profile"
            },
            Some(ui_icon(IconName::RefreshCw, 11.0, theme.palette.primary)),
            ButtonVariant::Secondary,
            theme,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.dispatch(AppCommand::RefreshProfile);
            cx.notify();
        }))
        .into_any_element();

        let mut popover = div()
            .child(popover_header(
                "Account Progress",
                Some(refresh_profile_btn),
                theme,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .py(px(6.0))
                    .child(stat_line("Total Mastery XP", format_int(s.total_mr_xp)))
                    .child(stat_line(
                        "Equipment",
                        format!("{} / {}", s.mastered_count, s.total_count),
                    ))
                    .child(stat_line(
                        "Star Chart",
                        if sc.has_any() {
                            format!(
                                "{}/{} (SP {}/{})",
                                sc.normal.done,
                                sc.normal.total,
                                sc.steel_path.done,
                                sc.steel_path.total
                            )
                        } else {
                            "—".to_owned()
                        },
                    ))
                    .child(stat_line(
                        "Junctions",
                        if sc.has_any() {
                            format!(
                                "{}/{}",
                                sc.junctions.done + sc.steel_path_junctions.done,
                                sc.junctions.total + sc.steel_path_junctions.total
                            )
                        } else {
                            "—".to_owned()
                        },
                    ))
                    .child(stat_line(
                        "Railjack Intrinsics",
                        if intr.has_any() {
                            format!("{}/{}", intr.railjack.done, intr.railjack.total)
                        } else {
                            "—".to_owned()
                        },
                    ))
                    .child(stat_line(
                        "Duviri Intrinsics",
                        if intr.has_any() {
                            format!("{}/{}", intr.drifter.done, intr.drifter.total)
                        } else {
                            "—".to_owned()
                        },
                    ))
                    .child(stat_line("Helminth Subsumed", s.subsumed_count.to_string())),
            );

        if !s.archon_shards.stock.is_empty() {
            let mut shards_wrap = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .px(px(12.0))
                .py(px(8.0))
                .border_t_1()
                .border_color(subtle_border);
            for st in &s.archon_shards.stock {
                let col = shard_color_hex(Some(st.color), theme);
                shards_wrap = shards_wrap.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(theme.radius_xs())
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_1()
                        .border_color(subtle_border)
                        .text_xs()
                        .child(
                            div()
                                .size(px(6.0))
                                .rounded(theme.radius_pip())
                                .bg(col.to_gpui_rgb()),
                        )
                        .child(
                            div()
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(format!(
                                    "{}{}",
                                    if st.tauforged { "Tau " } else { "" },
                                    st.color.label()
                                )),
                        )
                        .child(
                            div()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(format!("{}/{}", st.installed, st.unsocketed)),
                        ),
                );
            }
            popover = popover.child(shards_wrap);
        }

        popover = popover.child(
            div()
                .px(px(12.0))
                .py(px(7.0))
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_t_1()
                .border_color(subtle_border)
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(sync_status),
        );

        details_anchor = details_anchor.child(anchored_popover(
            "mastery-details-popover",
            300.0,
            popover,
            theme,
        ));
    }

    view_header(
        i18n.t(MsgKey::MasteryTitle),
        Some(
            header_stats_row()
                .child(mr_stat)
                .child(mastered_stat)
                .child(ready_stat)
                .child(details_anchor)
                .into_any_element(),
        ),
        theme,
    )
    .into_any_element()
}

// ============================================================================
// Primary Toolbar (Exact Inventory geometry: ghost tabs + Search + Filters + Dropdown)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn render_primary_toolbar(
    proj: &Arc<MasteryProjection>,
    catalog: &CatalogState,
    market: &Arc<MarketState>,
    view_state: &MasteryViewState,
    search_slot: AnyElement,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let subtle_border = theme.palette.border.to_hsla();

    let tabs: [(usize, String, AnyElement); 3] = [
        (
            0,
            "Next Up".to_owned(),
            nav_icon(
                catalog,
                NavEntry::Mastery,
                16.0,
                if view_state.active_tab == 0 {
                    theme.palette.primary
                } else {
                    theme.palette.muted
                },
            ),
        ),
        (
            1,
            "Collection".to_owned(),
            nav_icon(
                catalog,
                NavEntry::Inventory,
                16.0,
                if view_state.active_tab == 1 {
                    theme.palette.primary
                } else {
                    theme.palette.muted
                },
            ),
        ),
        (
            2,
            i18n.t(MsgKey::MasteryTabIncarnon).to_owned(),
            game_icon(
                catalog,
                "world_incarnon",
                IconName::Sparkles,
                16.0,
                if view_state.active_tab == 2 {
                    theme.palette.primary
                } else {
                    theme.palette.muted
                },
            ),
        ),
    ];

    let mut tab_strip = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));
    for (idx, label, icon_el) in tabs {
        let active = view_state.active_tab == idx;
        tab_strip = tab_strip.child(
            ghost_tab(
                format!("mastery-tab-{idx}"),
                label,
                Some(icon_el),
                active,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view_states.mastery.active_tab = idx;
                this.view_states.mastery.filters_open = false;
                this.view_states.mastery.sort_menu_open = false;
                this.view_states
                    .mastery
                    .scroll_handle
                    .scroll_to_item(0, ScrollStrategy::Top);
                dispatch_save_prefs(this);
                cx.notify();
            })),
        );
    }

    // Active filter badge count for the current tab.
    let active_filter_count = match view_state.active_tab {
        0 => {
            usize::from(view_state.hide_mr_locked)
                + usize::from(view_state.filter_prime.is_some())
                + usize::from(view_state.squad_size != 1)
        }
        1 => {
            usize::from(view_state.filter_prime.is_some())
                + usize::from(view_state.filter_vaulted.is_some())
                + usize::from(view_state.filter_helminth.is_some())
                + usize::from(view_state.filter_foundry.is_some())
        }
        _ => 0,
    };

    let filters_btn = toolbar_button(
        "mastery-filters-btn",
        if active_filter_count > 0 {
            format!("Filters ({active_filter_count})")
        } else {
            "Filters".to_owned()
        },
        Some(ui_icon(IconName::Funnel, 13.0, theme.palette.foreground)),
        None,
        view_state.filters_open || active_filter_count > 0,
        theme,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.mastery.filters_open = !this.view_states.mastery.filters_open;
        if this.view_states.mastery.filters_open {
            this.view_states.mastery.sort_menu_open = false;
            this.view_states.mastery.details_open = false;
        }
        cx.notify();
    }));

    let mut filters_anchor = div().relative().child(filters_btn);
    if view_state.filters_open {
        let mut pop_body = div().flex().flex_col().py(px(4.0));

        match view_state.active_tab {
            0 => {
                pop_body = pop_body
                    .child(
                        popover_check_row(
                            "m-f-hide-mr",
                            "Hide MR-locked",
                            view_state.hide_mr_locked,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.hide_mr_locked =
                                !this.view_states.mastery.hide_mr_locked;
                            dispatch_save_prefs(this);
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-f-prime",
                            "Prime only",
                            view_state.filter_prime == Some(true),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_prime =
                                if this.view_states.mastery.filter_prime == Some(true) {
                                    None
                                } else {
                                    Some(true)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-f-non-prime",
                            "Non-Prime only",
                            view_state.filter_prime == Some(false),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_prime =
                                if this.view_states.mastery.filter_prime == Some(false) {
                                    None
                                } else {
                                    Some(false)
                                };
                            cx.notify();
                        })),
                    );

                // Squad size for Relic odds
                let mut sq_row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child("Relic squad size"),
                    );
                let mut sq_btns = div()
                    .flex()
                    .flex_row()
                    .rounded(theme.radius_sm())
                    .overflow_hidden()
                    .border_1()
                    .border_color(subtle_border);
                for sz in 1..=4usize {
                    let active = view_state.squad_size == sz;
                    sq_btns = sq_btns.child(
                        div()
                            .id(format!("m-f-sq-{sz}"))
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(3.0))
                            .bg(if active {
                                theme.palette.primary.with_alpha(0.20)
                            } else {
                                theme.bg_deep().to_hsla()
                            })
                            .hover(|s| {
                                if active {
                                    s
                                } else {
                                    s.bg(theme.bg_hover().to_gpui_rgb())
                                }
                            })
                            .text_xs()
                            .font_weight(if active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.muted.to_gpui_rgb()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.view_states.mastery.squad_size = sz;
                                dispatch_save_prefs(this);
                                cx.notify();
                            }))
                            .child(format!("{sz}p")),
                    );
                }
                sq_row = sq_row.child(sq_btns);
                pop_body = pop_body.child(sq_row);

                if !proj.roadmap.missing_price_slugs.is_empty() {
                    let slugs = proj.roadmap.missing_price_slugs.clone();
                    let count = slugs.len();
                    let hydrating = market.hydrating_prices;
                    let done = market.hydrating_prices_done;
                    let total = market.hydrating_prices_total.max(1);
                    pop_body = pop_body.child(
                        div()
                            .id("m-f-hydrate")
                            .cursor_pointer()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px(px(10.0))
                            .py(px(8.0))
                            .mt(px(4.0))
                            .border_t_1()
                            .border_color(subtle_border)
                            .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch(AppCommand::HydrateMasteryPrices(slugs.clone()));
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(if hydrating {
                                        format!("Fetching prices ({done}/{total})...")
                                    } else {
                                        format!("Fetch missing prices ({count})")
                                    }),
                            )
                            .child(ui_icon(IconName::RefreshCw, 12.0, theme.palette.primary)),
                    );
                }
            }
            1 => {
                pop_body = pop_body
                    .child(
                        popover_check_row(
                            "m-c-prime",
                            "Prime only",
                            view_state.filter_prime == Some(true),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_prime =
                                if this.view_states.mastery.filter_prime == Some(true) {
                                    None
                                } else {
                                    Some(true)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-c-non-prime",
                            "Non-Prime only",
                            view_state.filter_prime == Some(false),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_prime =
                                if this.view_states.mastery.filter_prime == Some(false) {
                                    None
                                } else {
                                    Some(false)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-c-vaulted",
                            "Vaulted only",
                            view_state.filter_vaulted == Some(true),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_vaulted =
                                if this.view_states.mastery.filter_vaulted == Some(true) {
                                    None
                                } else {
                                    Some(true)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-c-unvaulted",
                            "Unvaulted only",
                            view_state.filter_vaulted == Some(false),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_vaulted =
                                if this.view_states.mastery.filter_vaulted == Some(false) {
                                    None
                                } else {
                                    Some(false)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-c-helminth-needed",
                            "Needs Helminth",
                            view_state.filter_helminth == Some(false),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_helminth =
                                if this.view_states.mastery.filter_helminth == Some(false) {
                                    None
                                } else {
                                    Some(false)
                                };
                            cx.notify();
                        })),
                    )
                    .child(
                        popover_check_row(
                            "m-c-foundry-ready",
                            "Craftable in Foundry",
                            view_state.filter_foundry == Some(0),
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view_states.mastery.filter_foundry =
                                if this.view_states.mastery.filter_foundry == Some(0) {
                                    None
                                } else {
                                    Some(0)
                                };
                            cx.notify();
                        })),
                    );
            }
            _ => {
                pop_body = pop_body.child(
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No additional filters for this tab."),
                );
            }
        }

        let active_tab = view_state.active_tab;
        let reset_slot = (active_filter_count > 0).then(|| {
            compact_action_button(
                "mastery-f-clear",
                "Reset",
                Some(ui_icon(IconName::X, 11.0, theme.palette.danger)),
                ButtonVariant::Danger,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                match active_tab {
                    0 => {
                        this.view_states.mastery.hide_mr_locked = false;
                        this.view_states.mastery.filter_prime = None;
                        this.view_states.mastery.squad_size = 1;
                        dispatch_save_prefs(this);
                    }
                    1 => {
                        this.view_states.mastery.filter_prime = None;
                        this.view_states.mastery.filter_vaulted = None;
                        this.view_states.mastery.filter_helminth = None;
                        this.view_states.mastery.filter_foundry = None;
                    }
                    _ => {}
                }
                cx.notify();
            }))
            .into_any_element()
        });

        let popover = div()
            .child(popover_header("Filters", reset_slot, theme))
            .child(pop_body);

        filters_anchor = filters_anchor.child(anchored_popover(
            "mastery-filters-popover",
            250.0,
            popover,
            theme,
        ));
    }

    // Rightmost dropdown (`Tier` on Next Up, `Sort` on Collection, `Status` on Incarnon).
    let (dropdown_title, current_opt_label, options): (&str, &str, Vec<(usize, &str)>) =
        match view_state.active_tab {
            0 => {
                let opts = vec![
                    (0, "All tiers"),
                    (1, "World"),
                    (2, "Ready to level"),
                    (3, "Craftable"),
                    (4, "From relics"),
                    (5, "Platinum"),
                ];
                let lbl = opts
                    .get(view_state.roadmap_mode)
                    .map_or("All tiers", |o| o.1);
                ("Effort tier", lbl, opts)
            }
            1 => {
                let opts = vec![
                    (0, "Name"),
                    (1, "Mastery XP"),
                    (2, "Owned"),
                    (3, "Parts"),
                    (4, "Platinum"),
                ];
                let lbl = opts.get(view_state.collection_sort).map_or("Name", |o| o.1);
                ("Sort by", lbl, opts)
            }
            _ => {
                let opts = vec![
                    (0, "All"),
                    (1, "Unlocked"),
                    (2, "Adapter owned"),
                    (3, "Missing"),
                ];
                let lbl = opts.get(view_state.incarnon_filter).map_or("All", |o| o.1);
                ("Status", lbl, opts)
            }
        };

    let sort_btn = toolbar_button(
        "mastery-sort-btn",
        current_opt_label,
        Some(ui_icon(
            IconName::ListFilter,
            13.0,
            theme.palette.foreground,
        )),
        Some(ui_icon(IconName::ChevronDown, 13.0, theme.palette.muted)),
        view_state.sort_menu_open,
        theme,
    )
    .on_click(cx.listener(|this, _, _, cx| {
        this.view_states.mastery.sort_menu_open = !this.view_states.mastery.sort_menu_open;
        if this.view_states.mastery.sort_menu_open {
            this.view_states.mastery.filters_open = false;
            this.view_states.mastery.details_open = false;
        }
        cx.notify();
    }));

    let mut sort_anchor = div().relative().child(sort_btn);
    if view_state.sort_menu_open {
        let active_tab = view_state.active_tab;
        let current_val = match active_tab {
            0 => view_state.roadmap_mode,
            1 => view_state.collection_sort,
            _ => view_state.incarnon_filter,
        };
        let mut opt_list = div().flex().flex_col().py(px(4.0));
        for (val, lbl) in options {
            let active = current_val == val;
            opt_list = opt_list.child(
                popover_option_row(
                    format!("mastery-opt-{active_tab}-{val}"),
                    lbl,
                    active,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    match active_tab {
                        0 => {
                            this.view_states.mastery.roadmap_mode = val;
                            dispatch_save_prefs(this);
                        }
                        1 => this.view_states.mastery.collection_sort = val,
                        _ => this.view_states.mastery.incarnon_filter = val,
                    }
                    this.view_states.mastery.sort_menu_open = false;
                    cx.notify();
                })),
            );
        }

        let sort_popover = div()
            .child(popover_header(dropdown_title, None, theme))
            .child(opt_list);

        sort_anchor = sort_anchor.child(anchored_popover(
            "mastery-sort-popover",
            195.0,
            sort_popover,
            theme,
        ));
    }

    toolbar_row(
        tab_strip.into_any_element(),
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(6.0))
                .flex_1()
                .min_w(px(300.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(140.0))
                        .max_w(px(260.0))
                        .child(search_slot),
                )
                .child(filters_anchor)
                .child(sort_anchor)
                .into_any_element(),
        ),
        theme,
    )
    .into_any_element()
}

// ============================================================================
// Tab 0: Next Up (Clean Native WarMon Triage List)
// ============================================================================

fn render_next_up_body(
    proj: &Arc<MasteryProjection>,
    catalog: &Arc<CatalogState>,
    has_inventory: bool,
    view_state: &MasteryViewState,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    if !has_inventory {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .rounded(theme.radius_lg())
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .child(empty_state(
                IconName::Award,
                i18n.t(MsgKey::MasteryNoInventoryTitle),
                i18n.t(MsgKey::MasteryNoInventoryBody),
                theme,
            ))
            .child(
                action_button(
                    "mastery-triage-configure-inv",
                    "Configure Inventory Source",
                    None,
                    ButtonVariant::Primary,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.navigate(
                        Route::Settings {
                            category: SettingsCategory::Inventory,
                        },
                        cx,
                    );
                })),
            )
            .into_any_element();
    }

    let rm = &proj.roadmap;
    let current_mr = proj.summary.rank;
    let q = view_state.search_query.trim().to_ascii_lowercase();
    let keep_entry =
        |e: &RoadmapEntry| matches_next_up_filter(e, &proj.items, current_mr, view_state, &q);

    let mut rows: Vec<TriageRow> = Vec::new();
    let mode = view_state.roadmap_mode;
    let is_world = |access: RoadmapAccessKind| {
        matches!(
            access,
            RoadmapAccessKind::StarChart | RoadmapAccessKind::Intrinsic
        )
    };
    let is_ready_to_level = |access: RoadmapAccessKind| {
        matches!(
            access,
            RoadmapAccessKind::Easy(
                MasteryRoadmapTier::Claimable
                    | MasteryRoadmapTier::ReadyToGild
                    | MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40
            )
        )
    };

    if mode == 0 || mode == 1 {
        let world_rows: Vec<_> = rm
            .easy
            .iter()
            .filter(|e| is_world(e.access) && keep_entry(e))
            .cloned()
            .collect();
        if !world_rows.is_empty() {
            let sum_xp: i64 = world_rows.iter().map(|e| e.mastery_xp_remaining).sum();
            rows.push(TriageRow::Header {
                title: "World".to_owned(),
                count: world_rows.len(),
                right_summary: format!("+{} XP", format_int(sum_xp)),
            });
            for e in world_rows {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }
    }

    if mode == 0 || mode == 2 {
        let ready: Vec<_> = rm
            .easy
            .iter()
            .filter(|e| is_ready_to_level(e.access) && keep_entry(e))
            .cloned()
            .collect();
        if !ready.is_empty() {
            let sum_xp: i64 = ready.iter().map(|e| e.mastery_xp_remaining).sum();
            rows.push(TriageRow::Header {
                title: "Ready to level".to_owned(),
                count: ready.len(),
                right_summary: format!("+{} XP", format_int(sum_xp)),
            });
            for e in ready {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }
    }

    if mode == 0 || mode == 3 {
        let craftable: Vec<_> = rm
            .easy
            .iter()
            .filter(|e| !is_world(e.access) && !is_ready_to_level(e.access) && keep_entry(e))
            .cloned()
            .collect();
        if !craftable.is_empty() {
            let sum_xp: i64 = craftable.iter().map(|e| e.mastery_xp_remaining).sum();
            rows.push(TriageRow::Header {
                title: "Craftable".to_owned(),
                count: craftable.len(),
                right_summary: format!("+{} XP", format_int(sum_xp)),
            });
            for e in craftable {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }
    }

    if mode == 0 || mode == 4 {
        let relics: Vec<_> = rm
            .relics
            .iter()
            .filter(|e| keep_entry(e))
            .cloned()
            .collect();
        if !relics.is_empty() {
            let sum_xp: i64 = relics.iter().map(|e| e.mastery_xp_remaining).sum();
            rows.push(TriageRow::Header {
                title: format!("From your relics ({}p squad)", view_state.squad_size),
                count: relics.len(),
                right_summary: format!("+{} XP", format_int(sum_xp)),
            });
            for e in relics {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }
    }

    if mode == 0 || mode == 5 {
        let plat: Vec<_> = rm
            .platinum_priced
            .iter()
            .filter(|e| keep_entry(e))
            .cloned()
            .collect();
        if !plat.is_empty() {
            let cheapest = plat
                .iter()
                .filter_map(|e| e.estimated_cost)
                .min()
                .unwrap_or(0);
            rows.push(TriageRow::Header {
                title: "Cheapest on Warframe.Market".to_owned(),
                count: plat.len(),
                right_summary: format!("from {cheapest}p"),
            });
            for e in plat {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }

        let unpriced: Vec<_> = rm
            .platinum_unpriced
            .iter()
            .filter(|e| keep_entry(e))
            .cloned()
            .collect();
        if !unpriced.is_empty() {
            rows.push(TriageRow::Header {
                title: "Unpriced tradables".to_owned(),
                count: unpriced.len(),
                right_summary: "Open Filters to fetch prices".to_owned(),
            });
            for e in unpriced {
                rows.push(TriageRow::Item { entry: Box::new(e) });
            }
        }
    }

    if rows.is_empty() {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_lg())
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .child(empty_state(
                IconName::Award,
                "No Matching Targets",
                "Clear your search or adjust the tier and filters.",
                theme,
            ))
            .into_any_element();
    }

    let total = rows.len();
    let rows = Arc::new(rows);
    let catalog = Arc::clone(catalog);
    let sb_theme = theme.clone();
    let theme_r = theme.clone();
    let scroll_handle = view_state.scroll_handle.clone();

    let list = uniform_list(
        "mastery-next-up-list",
        total,
        cx.processor(move |this, range: Range<usize>, _window, cx| {
            let mut batch_icons = Vec::new();
            let mut out = Vec::with_capacity(range.len());

            for idx in range {
                let Some(row) = rows.get(idx) else {
                    continue;
                };
                match row {
                    TriageRow::Header {
                        title,
                        count,
                        right_summary,
                    } => {
                        let mut hdr = div()
                            .w_full()
                            .h(px(62.0))
                            .pb(px(8.0))
                            .px(px(2.0))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_end();
                        if idx == 0 {
                            hdr = hdr.items_center().pb(px(0.0));
                        }
                        out.push(
                            hdr.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_baseline()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme_r.palette.foreground.to_gpui_rgb())
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme_r.palette.muted.to_gpui_rgb())
                                            .child(count.to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_r.palette.muted.to_gpui_rgb())
                                    .child(right_summary.clone()),
                            )
                            .into_any_element(),
                        );
                    }
                    TriageRow::Item { entry } => {
                        let path_str = entry.internal_path.as_str();
                        let is_world_row = matches!(
                            entry.access,
                            RoadmapAccessKind::StarChart | RoadmapAccessKind::Intrinsic
                        );
                        let mr_locked = entry.mastery_req > current_mr;
                        let inspect_path = entry.internal_path.clone();
                        let inspect_item = catalog.lookup_item(path_str).cloned();

                        let bay: AnyElement = if is_world_row {
                            let fallback = match path_str {
                                "/WarMon/World/StarChart" => IconName::Compass,
                                "/WarMon/World/SteelPath" => IconName::Shield,
                                _ => IconName::Sparkles,
                            };
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .w(px(60.0))
                                .h_full()
                                .bg(theme_r.bg_deep().to_gpui_rgb())
                                .border_r_1()
                                .border_color(theme_r.hairline_border())
                                .child(game_icon(
                                    &catalog,
                                    match path_str {
                                        "/WarMon/World/StarChart" => "nav_world",
                                        "/WarMon/World/SteelPath" => "world_steel_path",
                                        "/WarMon/Intrinsics/Railjack" => "world_railjack",
                                        _ => "world_duviri",
                                    },
                                    fallback,
                                    40.0,
                                    theme_r.palette.primary,
                                ))
                                .into_any_element()
                        } else {
                            artwork_bay(
                                &catalog,
                                path_str,
                                &entry.category_label,
                                60.0,
                                40.0,
                                None,
                                &theme_r,
                                &mut batch_icons,
                            )
                        };

                        let show_part_pips = !entry.components.is_empty()
                            && !matches!(
                                entry.access,
                                RoadmapAccessKind::Easy(
                                    MasteryRoadmapTier::Claimable
                                        | MasteryRoadmapTier::ReadyToGild
                                        | MasteryRoadmapTier::OwnedUnmasteredOrPartialRank40
                                        | MasteryRoadmapTier::Building
                                ) | RoadmapAccessKind::StarChart
                                    | RoadmapAccessKind::Intrinsic
                            );
                        let verb = action_verb_for_roadmap(entry);
                        let recipe_warn = entry.used_in_recipes.first().cloned();

                        let value_col: AnyElement = if let Some(cost) = entry.estimated_cost
                            && entry.access == RoadmapAccessKind::Platinum
                        {
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(
                                                    theme_r.palette.foreground.to_gpui_rgb(),
                                                )
                                                .child(format_int(cost)),
                                        )
                                        .child(game_icon(
                                            &catalog,
                                            "platinum",
                                            IconName::Coins,
                                            14.0,
                                            theme_r.semantic.currency_plat,
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme_r.palette.muted.to_gpui_rgb())
                                        .child(format!(
                                            "+{} XP",
                                            format_int(entry.mastery_xp_remaining)
                                        )),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .text_right()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme_r.palette.primary.to_gpui_rgb())
                                .child(format!("+{} XP", format_int(entry.mastery_xp_remaining)))
                                .into_any_element()
                        };

                        out.push(
                            div()
                                .w_full()
                                .h(px(62.0))
                                .pb(px(6.0))
                                .child(
                                    div()
                                        .id(format!("triage-row-{idx}"))
                                        .cursor_pointer()
                                        .w_full()
                                        .h_full()
                                        .flex()
                                        .flex_row()
                                        .items_stretch()
                                        .rounded(theme_r.radius_md())
                                        .overflow_hidden()
                                        .bg(theme_r.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(theme_r.hairline_border())
                                        .hover(|st| {
                                            st.bg(theme_r.palette.elevated.to_gpui_rgb())
                                                .border_color(theme_r.strong_border())
                                        })
                                        .when(!is_world_row, |el| {
                                            el.on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_inspector(
                                                    InspectorTarget::ItemDetail {
                                                        internal_path: inspect_path.clone(),
                                                        item: inspect_item.clone(),
                                                    },
                                                    cx,
                                                );
                                            }))
                                        })
                                        .child(bay)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px(px(12.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(12.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(8.0))
                                                                .min_w_0()
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_sm()
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(
                                                                            theme_r
                                                                                .palette
                                                                                .foreground
                                                                                .to_gpui_rgb(),
                                                                        )
                                                                        .child(entry.name.clone()),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .text_xs()
                                                                        .text_color(
                                                                            theme_r
                                                                                .palette
                                                                                .muted
                                                                                .to_gpui_rgb(),
                                                                        )
                                                                        .child(
                                                                            entry
                                                                                .category_label
                                                                                .clone(),
                                                                        ),
                                                                )
                                                                .when(
                                                                    entry.is_dojo_research,
                                                                    |el| {
                                                                        el.child(subtle_tag(
                                                                            "Dojo",
                                                                            theme_r.palette.muted,
                                                                            None,
                                                                        ))
                                                                    },
                                                                )
                                                                .when(mr_locked, |el| {
                                                                    el.child(subtle_tag(
                                                                        format!(
                                                                            "MR {}",
                                                                            entry.mastery_req
                                                                        ),
                                                                        theme_r.palette.warning,
                                                                        None,
                                                                    ))
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(8.0))
                                                                .min_w_0()
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_xs()
                                                                        .text_color(
                                                                            theme_r
                                                                                .palette
                                                                                .muted
                                                                                .to_gpui_rgb(),
                                                                        )
                                                                        .child(verb),
                                                                )
                                                                .when_some(
                                                                    recipe_warn,
                                                                    |el, used_in| {
                                                                        el.child(subtle_tag(
                                                                            format!(
                                                                                "Used in {used_in}"
                                                                            ),
                                                                            theme_r.palette.warning,
                                                                            None,
                                                                        ))
                                                                    },
                                                                ),
                                                        ),
                                                )
                                                .when(show_part_pips, |el| {
                                                    el.child(render_part_pips(
                                                        &entry.components,
                                                        &theme_r,
                                                    ))
                                                })
                                                .child(value_col),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                }
            }

            if !batch_icons.is_empty() {
                this.enqueue_missing_icons(batch_icons);
            }
            out
        }),
    );

    virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
}

// ============================================================================
// Tab 1: Collection + Incomplete Sets (Exact Inventory Card Grammar)
// ============================================================================

fn render_collection_body(
    proj: &Arc<MasteryProjection>,
    catalog: &Arc<CatalogState>,
    view_state: &MasteryViewState,
    content_width_px: f32,
    theme: &WarMonTheme,
    i18n: &I18n,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let mut cat_tabs: Vec<(CollectionCategoryTab, String)> =
        vec![(CollectionCategoryTab::All, "All".to_owned())];
    for c in MasteryCategory::ALL {
        cat_tabs.push((CollectionCategoryTab::Category(c), c.label().to_owned()));
    }
    cat_tabs.push((
        CollectionCategoryTab::IncompleteSets,
        format!(
            "{} ({})",
            i18n.t(MsgKey::MasteryCollectionIncompleteSets),
            proj.incomplete_sets.len()
        ),
    ));

    let mut cat_strip = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(2.0));
    for (tab_key, lbl) in cat_tabs {
        let active = view_state.collection_category == tab_key;
        cat_strip = cat_strip.child(
            div()
                .id(format!("col-cat-{lbl}"))
                .cursor_pointer()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(theme.radius_sm())
                .bg(if active {
                    theme.palette.primary.with_alpha(0.14)
                } else {
                    theme.palette.background.with_alpha(0.0)
                })
                .border_1()
                .border_color(if active {
                    theme.strong_border()
                } else {
                    theme.palette.background.with_alpha(0.0)
                })
                .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.mastery.collection_category = tab_key;
                    this.view_states
                        .mastery
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }))
                .child(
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
                        .child(lbl),
                ),
        );
    }

    let q = view_state.search_query.trim().to_ascii_lowercase();

    if view_state.collection_category == CollectionCategoryTab::IncompleteSets {
        let sets: Vec<_> = proj
            .incomplete_sets
            .iter()
            .filter(|s| {
                if view_state.filter_prime == Some(false) {
                    return false;
                }
                if let Some(v) = view_state.filter_vaulted
                    && s.vaulted != v
                {
                    return false;
                }
                q.is_empty() || s.name.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect();

        let body: AnyElement = if sets.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius_lg())
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .child(empty_state(
                    IconName::Layers,
                    "No Incomplete Prime Sets",
                    "Unmastered Prime sets where you own at least one part appear here.",
                    theme,
                ))
                .into_any_element()
        } else {
            let total = sets.len();
            let sets = Arc::new(sets);
            let catalog = Arc::clone(catalog);
            let sb_theme = theme.clone();
            let theme_s = theme.clone();
            let scroll_handle = view_state.scroll_handle.clone();

            let list = uniform_list(
                "mastery-incomplete-sets-list",
                total,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    let mut batch_icons = Vec::new();
                    let mut out = Vec::with_capacity(range.len());
                    for idx in range {
                        let Some(set) = sets.get(idx) else {
                            continue;
                        };
                        let p = set.internal_path.as_str();
                        let inspect_path = set.internal_path.clone();
                        let inspect_item = catalog.lookup_item(p).cloned();

                        out.push(
                            div()
                                .w_full()
                                .h(px(62.0))
                                .pb(px(6.0))
                                .child(
                                    div()
                                        .id(format!("inc-set-row-{idx}"))
                                        .cursor_pointer()
                                        .w_full()
                                        .h_full()
                                        .flex()
                                        .flex_row()
                                        .items_stretch()
                                        .rounded(theme_s.radius_md())
                                        .overflow_hidden()
                                        .bg(theme_s.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(theme_s.hairline_border())
                                        .hover(|st| {
                                            st.bg(theme_s.palette.elevated.to_gpui_rgb())
                                                .border_color(theme_s.strong_border())
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_inspector(
                                                InspectorTarget::ItemDetail {
                                                    internal_path: inspect_path.clone(),
                                                    item: inspect_item.clone(),
                                                },
                                                cx,
                                            );
                                        }))
                                        .child(artwork_bay(
                                            &catalog,
                                            p,
                                            "Prime",
                                            60.0,
                                            40.0,
                                            None,
                                            &theme_s,
                                            &mut batch_icons,
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .px(px(12.0))
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap(px(12.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_sm()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(
                                                                    theme_s
                                                                        .palette
                                                                        .foreground
                                                                        .to_gpui_rgb(),
                                                                )
                                                                .child(set.name.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(
                                                                    theme_s
                                                                        .palette
                                                                        .muted
                                                                        .to_gpui_rgb(),
                                                                )
                                                                .child(format!(
                                                                    "{}/{} parts owned, missing {}",
                                                                    set.parts_owned,
                                                                    set.parts_total,
                                                                    set.missing_parts
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .child(
                                                            div()
                                                                .text_sm()
                                                                .font_weight(FontWeight::BOLD)
                                                                .text_color(
                                                                    theme_s
                                                                        .palette
                                                                        .foreground
                                                                        .to_gpui_rgb(),
                                                                )
                                                                .child(
                                                                    set.estimated_cost.map_or_else(
                                                                        || "—".to_owned(),
                                                                        format_int,
                                                                    ),
                                                                ),
                                                        )
                                                        .child(game_icon(
                                                            &catalog,
                                                            "platinum",
                                                            IconName::Coins,
                                                            14.0,
                                                            theme_s.semantic.currency_plat,
                                                        )),
                                                ),
                                        ),
                                )
                                .into_any_element(),
                        );
                    }
                    if !batch_icons.is_empty() {
                        this.enqueue_missing_icons(batch_icons);
                    }
                    out
                }),
            );
            virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
        };

        return div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(cat_strip)
            .child(body)
            .into_any_element();
    }

    let status_tabs: [(usize, &str); 4] = [
        (0, i18n.t(MsgKey::MasteryStatusAll)),
        (1, i18n.t(MsgKey::MasteryStatusMissing)),
        (2, i18n.t(MsgKey::MasteryStatusInProgress)),
        (3, i18n.t(MsgKey::MasteryStatusMastered)),
    ];
    let mut status_strip = div().flex().flex_row().items_center().gap(px(2.0));
    for (idx, lbl) in status_tabs {
        let active = view_state.collection_status == idx;
        status_strip = status_strip.child(
            div()
                .id(format!("col-st-{idx}"))
                .cursor_pointer()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(theme.radius_sm())
                .bg(if active {
                    theme.palette.primary.with_alpha(0.14)
                } else {
                    theme.palette.background.with_alpha(0.0)
                })
                .border_1()
                .border_color(if active {
                    theme.strong_border()
                } else {
                    theme.palette.background.with_alpha(0.0)
                })
                .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.mastery.collection_status = idx;
                    cx.notify();
                }))
                .child(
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
                        .child(lbl.to_owned()),
                ),
        );
    }

    let sub_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(cat_strip)
        .child(status_strip);

    let mut indices: Vec<usize> = proj
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| matches_collection_filter(it, view_state, &q).then_some(i))
        .collect();

    match view_state.collection_sort {
        1 => indices.sort_by(|&a, &b| {
            proj.items[b]
                .mastery_xp_remaining
                .cmp(&proj.items[a].mastery_xp_remaining)
                .then_with(|| proj.items[a].name.cmp(&proj.items[b].name))
        }),
        2 => indices.sort_by(|&a, &b| {
            proj.items[b]
                .owned
                .cmp(&proj.items[a].owned)
                .then_with(|| proj.items[a].name.cmp(&proj.items[b].name))
        }),
        3 => indices.sort_by(|&a, &b| {
            proj.items[b]
                .parts_owned
                .cmp(&proj.items[a].parts_owned)
                .then_with(|| proj.items[a].name.cmp(&proj.items[b].name))
        }),
        4 => indices.sort_by(|&a, &b| {
            proj.items[b]
                .root_price
                .unwrap_or(-1)
                .cmp(&proj.items[a].root_price.unwrap_or(-1))
                .then_with(|| proj.items[a].name.cmp(&proj.items[b].name))
        }),
        _ => indices.sort_by(|&a, &b| {
            proj.items[a]
                .name
                .to_ascii_lowercase()
                .cmp(&proj.items[b].name.to_ascii_lowercase())
        }),
    }

    let content_el: AnyElement = if indices.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme.radius_lg())
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .child(empty_state(
                IconName::Award,
                "No Matching Equipment",
                "Adjust your category, status, or filters.",
                theme,
            ))
            .into_any_element()
    } else {
        let cols = if content_width_px < 700.0 {
            1u16
        } else if content_width_px < 1040.0 {
            2
        } else if content_width_px < 1420.0 {
            3
        } else {
            4
        }
        .min(indices.len().max(1) as u16);
        let cols_usize = usize::from(cols.max(1));
        let row_count = indices.len().div_ceil(cols_usize);
        let indices = Arc::new(indices);
        let proj_c = Arc::clone(proj);
        let catalog = Arc::clone(catalog);
        let sb_theme = theme.clone();
        let theme_g = theme.clone();
        let scroll_handle = view_state.scroll_handle.clone();

        let list = uniform_list(
            "mastery-col-grid",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, cx| {
                let mut batch_icons = Vec::new();
                let mut rows = Vec::with_capacity(range.len());
                for row_idx in range {
                    let start = row_idx * cols_usize;
                    let end = (start + cols_usize).min(indices.len());
                    if start >= end {
                        continue;
                    }
                    let slice = &indices[start..end];
                    let mut grid_row = div()
                        .w_full()
                        .grid()
                        .grid_cols(slice.len() as u16)
                        .gap(px(8.0));
                    for (off, &entry_idx) in slice.iter().enumerate() {
                        let Some(it) = proj_c.items.get(entry_idx) else {
                            continue;
                        };
                        let idx = start + off;
                        grid_row = grid_row.child(render_collection_card(
                            it,
                            idx,
                            &catalog,
                            &theme_g,
                            &mut batch_icons,
                            cx,
                        ));
                    }
                    rows.push(
                        div()
                            .w_full()
                            .pb(px(8.0))
                            .child(grid_row)
                            .into_any_element(),
                    );
                }
                if !batch_icons.is_empty() {
                    this.enqueue_missing_icons(batch_icons);
                }
                rows
            }),
        );
        virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
    };

    div()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(sub_bar)
        .child(content_el)
        .into_any_element()
}

fn status_spec(status: MasteryStatus, theme: &WarMonTheme) -> (&'static str, HexColor) {
    match status {
        MasteryStatus::Mastered => ("Mastered", theme.palette.primary),
        MasteryStatus::PartiallyMastered => ("30/40", theme.palette.warning),
        MasteryStatus::Ungilded => ("Ungilded", theme.palette.warning),
        MasteryStatus::InProgress => ("Leveling", theme.palette.foreground),
        MasteryStatus::Missing => ("Unmastered", theme.palette.muted),
    }
}

/// Sharp horizontal card matching `Inventory` cards (74px recessed artwork bay + 1px hairline).
fn render_collection_card(
    it: &MasteryItemEntry,
    idx: usize,
    catalog: &Arc<CatalogState>,
    theme: &WarMonTheme,
    missing_icons: &mut Vec<String>,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let p = it.internal_path.as_str();
    let (st_lbl, st_col) = status_spec(it.status, theme);
    let inspect_path = it.internal_path.clone();
    let inspect_item = catalog.lookup_item(p).cloned();
    let is_mastered = it.status == MasteryStatus::Mastered;

    let rank_badge = if it.rank > 0 {
        Some(format!("R{}", it.rank))
    } else {
        None
    };

    let card_border = if it.vaulted {
        theme.semantic.badge_vaulted.with_alpha(0.32)
    } else {
        theme.hairline_border()
    };

    div()
        .id(format!("col-card-{idx}"))
        .cursor_pointer()
        .w_full()
        .h(px(76.0))
        .flex()
        .flex_row()
        .items_stretch()
        .rounded(theme.radius_md())
        .overflow_hidden()
        .bg(theme.palette.surface.to_gpui_rgb())
        .border_1()
        .border_color(card_border)
        .hover(|st| {
            st.bg(theme.palette.elevated.to_gpui_rgb())
                .border_color(theme.strong_border())
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_inspector(
                InspectorTarget::ItemDetail {
                    internal_path: inspect_path.clone(),
                    item: inspect_item.clone(),
                },
                cx,
            );
        }))
        .child(artwork_bay(
            catalog,
            p,
            it.category.label(),
            74.0,
            48.0,
            rank_badge,
            theme,
            missing_icons,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(12.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(it.name.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_xs()
                                        .text_color(theme.palette.muted.to_gpui_rgb())
                                        .child(it.category.label()),
                                )
                                .when(it.vaulted, |el| {
                                    el.child(subtle_tag(
                                        "Vaulted",
                                        theme.semantic.badge_vaulted,
                                        None,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(st_col.to_gpui_rgb())
                                .child(if is_mastered {
                                    st_lbl.to_owned()
                                } else {
                                    format!("+{}", format_compact(it.mastery_xp_remaining))
                                }),
                        ),
                ),
        )
        .into_any_element()
}

// ============================================================================
// Tab 2: Incarnon Tracker
// ============================================================================

#[cfg(test)]
fn collect_missing_incarnon_icons<'a>(
    entries: impl IntoIterator<Item = &'a warmon_domain::IncarnonEntryView>,
    catalog: &CatalogState,
) -> Vec<String> {
    let mut missing = Vec::new();
    for entry in entries {
        if let Some(path) = entry.icon_path.as_ref().or(entry.internal_path.as_ref()) {
            let _ = resolve_item_icon(catalog, path.as_str(), &mut missing);
        }
    }
    missing
}

fn render_incarnon_body(
    proj: &Arc<MasteryProjection>,
    catalog: &Arc<CatalogState>,
    world: &Arc<WorldState>,
    view_state: &MasteryViewState,
    content_width_px: f32,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let unlocked = proj
        .incarnon
        .iter()
        .filter(|i| i.status == IncarnonStatus::Unlocked)
        .count();
    let total = proj.incarnon.len();

    let week_text = world
        .snapshot
        .circuit
        .as_ref()
        .filter(|c| !c.steel_path_incarnons.is_empty())
        .map(|c| format!("This week: {}", c.steel_path_incarnons.join(", ")));

    let summary_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .text_xs()
        .child(
            div()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(format!("{unlocked} / {total} unlocked")),
        )
        .when_some(week_text, |el, wt| {
            el.child(
                div()
                    .text_color(theme.palette.primary.to_gpui_rgb())
                    .child(wt),
            )
        });

    let q = view_state.search_query.trim().to_ascii_lowercase();
    let matches_f = |e: &warmon_domain::IncarnonEntryView| {
        let status_ok = match view_state.incarnon_filter {
            1 => e.status == IncarnonStatus::Unlocked,
            2 => e.status == IncarnonStatus::AdapterOwned,
            3 => e.status == IncarnonStatus::Missing,
            _ => true,
        };
        status_ok && (q.is_empty() || e.name.to_ascii_lowercase().contains(&q))
    };

    let render_card = |idx: usize,
                       e: &warmon_domain::IncarnonEntryView,
                       missing_icons: &mut Vec<String>,
                       cx: &mut Context<ShellRoot>| {
        let (st_lbl, st_col) = match e.status {
            IncarnonStatus::Unlocked => (
                e.evolution
                    .map_or_else(|| "Unlocked".to_owned(), |ev| format!("Evo {ev}/5")),
                theme.palette.primary,
            ),
            IncarnonStatus::AdapterOwned => (
                format!("Adapter x{}", e.adapter_count),
                theme.palette.warning,
            ),
            IncarnonStatus::Missing => match e.circuit_weeks {
                Some(0) => ("This week".to_owned(), theme.palette.primary),
                Some(1) => ("Next week".to_owned(), theme.palette.foreground),
                Some(w) => (format!("In {w}w"), theme.palette.muted),
                None if e.blueprint_owned => {
                    ("Blueprint owned".to_owned(), theme.palette.foreground)
                }
                None => ("Missing".to_owned(), theme.palette.muted),
            },
        };
        let mut pips = div().flex().flex_row().gap(px(3.0));
        let evo = e.evolution.unwrap_or(0);
        for tier in 1..=5u8 {
            pips = pips.child(div().w(px(12.0)).h(px(3.0)).rounded(theme.radius_pip()).bg(
                if tier <= evo {
                    theme.palette.primary.to_gpui_rgb()
                } else {
                    theme.bg_deep().to_gpui_rgb()
                },
            ));
        }
        let inspect = e.internal_path.clone().map(|p| {
            let it = catalog.lookup_item(p.as_str()).cloned();
            (p, it)
        });
        let bay: AnyElement = match e.icon_path.as_ref().or(e.internal_path.as_ref()) {
            Some(p) => artwork_bay(
                catalog,
                p.as_str(),
                e.slot,
                58.0,
                38.0,
                None,
                theme,
                missing_icons,
            ),
            None => div()
                .w(px(58.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.bg_deep().to_gpui_rgb())
                .border_r_1()
                .border_color(theme.hairline_border())
                .child(game_icon(
                    catalog,
                    "world_incarnon",
                    IconName::Sparkles,
                    22.0,
                    theme.palette.primary,
                ))
                .into_any_element(),
        };

        div()
            .id(format!("inc-card-{idx}"))
            .cursor_pointer()
            .h(px(58.0))
            .flex()
            .flex_row()
            .items_stretch()
            .rounded(theme.radius_md())
            .overflow_hidden()
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .hover(|st| {
                st.bg(theme.palette.elevated.to_gpui_rgb())
                    .border_color(theme.strong_border())
            })
            .when_some(inspect, |el, (ip, ii)| {
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.open_inspector(
                        InspectorTarget::ItemDetail {
                            internal_path: ip.clone(),
                            item: ii.clone(),
                        },
                        cx,
                    );
                }))
            })
            .child(bay)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_baseline()
                                    .gap(px(7.0))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.palette.foreground.to_gpui_rgb())
                                            .child(e.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child(e.slot),
                                    ),
                            )
                            .child(pips),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(st_col.to_gpui_rgb())
                            .child(st_lbl),
                    ),
            )
    };

    let genesis: Vec<_> = proj
        .incarnon
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == IncarnonKind::Genesis && matches_f(e))
        .collect();
    let native: Vec<_> = proj
        .incarnon
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == IncarnonKind::Native && matches_f(e))
        .collect();

    let mut missing_icons = Vec::new();

    let mut scroll = div()
        .id("incarnon-scroll")
        .track_scroll(&view_state.panel_scroll_handle)
        .size_full()
        .overflow_y_scroll()
        .pr(px(14.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(summary_row);

    let inc_cols = responsive_grid_columns(content_width_px, 340.0, 4);
    if !genesis.is_empty() {
        let mut grid = div()
            .w_full()
            .grid()
            .grid_cols(inc_cols.min(genesis.len() as u16))
            .gap(px(8.0));
        for (idx, e) in genesis {
            grid = grid.child(render_card(idx, e, &mut missing_icons, cx));
        }
        scroll = scroll
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .child("Steel Path Circuit adapters"),
            )
            .child(grid);
    }

    if !native.is_empty() {
        let mut grid = div()
            .w_full()
            .grid()
            .grid_cols(inc_cols.min(native.len() as u16))
            .gap(px(8.0));
        for (idx, e) in native {
            grid = grid.child(render_card(idx, e, &mut missing_icons, cx));
        }
        scroll = scroll
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .child("Native Incarnon weapons"),
            )
            .child(grid);
    }

    let el = div()
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(scroll)
        .child(vertical_scrollbar(
            &view_state.panel_scroll_handle,
            theme,
            false,
        ))
        .into_any_element();

    (el, missing_icons)
}

fn matches_next_up_filter(
    e: &RoadmapEntry,
    items: &[MasteryItemEntry],
    current_mr: i32,
    view_state: &MasteryViewState,
    q: &str,
) -> bool {
    if view_state.hide_mr_locked && e.mastery_req > current_mr {
        return false;
    }
    if let Some(p) = view_state.filter_prime {
        let is_prime = e
            .item_index
            .and_then(|idx| items.get(idx))
            .is_some_and(|it| it.is_prime);
        if is_prime != p {
            return false;
        }
    }
    q.is_empty()
        || e.name.to_ascii_lowercase().contains(q)
        || e.category_label.to_ascii_lowercase().contains(q)
        || e.detail_subtitle.to_ascii_lowercase().contains(q)
}

fn matches_collection_filter(
    it: &MasteryItemEntry,
    view_state: &MasteryViewState,
    q: &str,
) -> bool {
    if let CollectionCategoryTab::Category(cat) = view_state.collection_category
        && it.category != cat
    {
        return false;
    }
    match view_state.collection_status {
        1 if it.status != MasteryStatus::Missing => return false,
        2 if !it.status.is_in_progress_bucket() => return false,
        3 if it.status != MasteryStatus::Mastered => return false,
        _ => {}
    }
    if let Some(p) = view_state.filter_prime
        && it.is_prime != p
    {
        return false;
    }
    if let Some(v) = view_state.filter_vaulted
        && it.vaulted != v
    {
        return false;
    }
    if let Some(h) = view_state.filter_helminth
        && it.helminth_subsumed != Some(h)
    {
        return false;
    }
    match view_state.filter_foundry {
        Some(0)
            if !matches!(
                it.foundry_status,
                Some(FoundryStatus::ReadyDirect | FoundryStatus::ReadyChain)
            ) =>
        {
            return false;
        }
        Some(1) if it.foundry_status != Some(FoundryStatus::InProgress) => return false,
        Some(2) if it.foundry_status != Some(FoundryStatus::Claimable) => return false,
        _ => {}
    }
    q.is_empty()
        || it.name.to_ascii_lowercase().contains(q)
        || it.category.label().to_ascii_lowercase().contains(q)
}

#[cfg(test)]
mod tests {
    use warmon_domain::InternalPath;

    use super::*;

    fn sample_item(path: &str, name: &str, is_prime: bool, vaulted: bool) -> MasteryItemEntry {
        MasteryItemEntry {
            internal_path: InternalPath::normalize(path).expect("valid path"),
            name: name.to_owned(),
            category: MasteryCategory::Primary,
            status: MasteryStatus::Missing,
            rank: 0,
            max_rank: 30,
            affinity_xp: 0,
            mastery_xp_earned: 0,
            mastery_xp_total: 3_000,
            mastery_xp_remaining: 3_000,
            owned: false,
            foundry_status: None,
            vaulted,
            tradable: is_prime,
            is_prime,
            mastery_req: 8,
            helminth_subsumed: None,
            wfm_slug: None,
            root_price: None,
            estimated_cost: None,
            unpriced_missing_slugs: Vec::new(),
            components: Vec::new(),
            parts_owned: 0,
            parts_total: 0,
            pinned: false,
            archon_slots: Vec::new(),
            is_dojo_research: false,
            market_credit_bp: None,
            used_in_recipes: Vec::new(),
        }
    }

    fn sample_roadmap_entry(
        item_index: Option<usize>,
        path: &str,
        name: &str,
        access: RoadmapAccessKind,
    ) -> RoadmapEntry {
        RoadmapEntry {
            item_index,
            internal_path: InternalPath::normalize(path).expect("valid path"),
            name: name.to_owned(),
            category_label: "Primary".to_owned(),
            access,
            mastery_xp_remaining: 3_000,
            mastery_req: 8,
            is_dojo_research: false,
            rank: 0,
            max_rank: 30,
            parts_owned: 0,
            parts_total: 0,
            components: Vec::new(),
            relic_probability: None,
            relevant_relic_count: 0,
            estimated_cost: None,
            xp_per_platinum: None,
            pinned: false,
            detail_subtitle: String::new(),
            used_in_recipes: Vec::new(),
        }
    }

    #[test]
    fn prime_filter_applies_to_collection_and_next_up() {
        let items = vec![
            sample_item("/Lotus/Weapons/Tenno/Rifle/Braton", "Braton", false, false),
            sample_item(
                "/Lotus/Weapons/Tenno/Rifle/BratonPrime",
                "Braton Prime",
                true,
                false,
            ),
            sample_item(
                "/Lotus/Weapons/Tenno/Rifle/BoltorPrime",
                "Boltor Prime",
                true,
                true,
            ),
        ];

        let mut vs = MasteryViewState::initial();
        assert!(matches_collection_filter(&items[0], &vs, ""));
        assert!(matches_collection_filter(&items[1], &vs, ""));

        vs.filter_prime = Some(true);
        assert!(!matches_collection_filter(&items[0], &vs, ""));
        assert!(matches_collection_filter(&items[1], &vs, ""));
        assert!(matches_collection_filter(&items[2], &vs, ""));

        // Combines with Vaulted filter.
        vs.filter_vaulted = Some(true);
        assert!(!matches_collection_filter(&items[1], &vs, ""));
        assert!(matches_collection_filter(&items[2], &vs, ""));

        // Non-Prime only excludes Prime items.
        vs.filter_vaulted = None;
        vs.filter_prime = Some(false);
        assert!(matches_collection_filter(&items[0], &vs, ""));
        assert!(!matches_collection_filter(&items[1], &vs, ""));
        assert!(!matches_collection_filter(&items[2], &vs, ""));

        // Next Up: Prime only keeps Prime equipment and excludes non-Prime and synthetic World rows.
        let non_prime_rm = sample_roadmap_entry(
            Some(0),
            "/Lotus/Weapons/Tenno/Rifle/Braton",
            "Braton",
            RoadmapAccessKind::Easy(MasteryRoadmapTier::Buildable),
        );
        let prime_rm = sample_roadmap_entry(
            Some(1),
            "/Lotus/Weapons/Tenno/Rifle/BratonPrime",
            "Braton Prime",
            RoadmapAccessKind::Relics,
        );
        let world_rm = sample_roadmap_entry(
            None,
            "/Lotus/Types/World/StarChart",
            "Star Chart",
            RoadmapAccessKind::StarChart,
        );
        vs.filter_prime = Some(true);
        assert!(!matches_next_up_filter(&non_prime_rm, &items, 20, &vs, ""));
        assert!(matches_next_up_filter(&prime_rm, &items, 20, &vs, ""));
        assert!(!matches_next_up_filter(&world_rm, &items, 20, &vs, ""));

        // Next Up: Non-Prime only excludes Prime equipment and keeps non-Prime rows.
        vs.filter_prime = Some(false);
        assert!(matches_next_up_filter(&non_prime_rm, &items, 20, &vs, ""));
        assert!(!matches_next_up_filter(&prime_rm, &items, 20, &vs, ""));
        assert!(matches_next_up_filter(&world_rm, &items, 20, &vs, ""));
    }

    #[test]
    fn incarnon_tab_collects_only_uncached_icon_paths() {
        let mut catalog = CatalogState::default();
        catalog.icon_paths.insert(
            "/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/BratonIncarnonUnlocker"
                .to_owned(),
            std::path::PathBuf::from("/tmp/braton_incarnon.png"),
        );

        let entries = [
            warmon_domain::IncarnonEntryView {
                kind: IncarnonKind::Genesis,
                name: "Braton".to_owned(),
                slot: "Primary",
                internal_path: Some(warmon_domain::InternalPath::normalize_lossy(
                    "/Lotus/Weapons/Tenno/Rifle/Rifle",
                )),
                icon_path: Some(warmon_domain::InternalPath::normalize_lossy(
                    "/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/BratonIncarnonUnlocker",
                )),
                status: IncarnonStatus::Unlocked,
                weapon_owned: true,
                blueprint_owned: false,
                adapter_count: 0,
                evolution: Some(5),
                circuit_weeks: Some(0),
            },
            warmon_domain::IncarnonEntryView {
                kind: IncarnonKind::Genesis,
                name: "Torid".to_owned(),
                slot: "Primary",
                internal_path: Some(warmon_domain::InternalPath::normalize_lossy(
                    "/Lotus/Weapons/ClanTech/Bio/BioWeapon",
                )),
                icon_path: Some(warmon_domain::InternalPath::normalize_lossy(
                    "/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/ToridIncarnonUnlocker",
                )),
                status: IncarnonStatus::Missing,
                weapon_owned: false,
                blueprint_owned: false,
                adapter_count: 0,
                evolution: None,
                circuit_weeks: Some(4),
            },
            warmon_domain::IncarnonEntryView {
                kind: IncarnonKind::Native,
                name: "Felarx".to_owned(),
                slot: "Primary",
                internal_path: Some(warmon_domain::InternalPath::normalize_lossy(
                    "/Lotus/Weapons/Tenno/Zariman/LongGuns/PumpShotgun/ZarimanPumpShotgun",
                )),
                icon_path: None,
                status: IncarnonStatus::Missing,
                weapon_owned: false,
                blueprint_owned: false,
                adapter_count: 0,
                evolution: None,
                circuit_weeks: None,
            },
            warmon_domain::IncarnonEntryView {
                kind: IncarnonKind::Native,
                name: "Unmatched".to_owned(),
                slot: "Melee",
                internal_path: None,
                icon_path: None,
                status: IncarnonStatus::Missing,
                weapon_owned: false,
                blueprint_owned: false,
                adapter_count: 0,
                evolution: None,
                circuit_weeks: None,
            },
        ];

        assert_eq!(
            collect_missing_incarnon_icons(entries.iter(), &catalog),
            vec![
                "/Lotus/Types/Items/MiscItems/IncarnonAdapters/Primary/ToridIncarnonUnlocker"
                    .to_owned(),
                "/Lotus/Weapons/Tenno/Zariman/LongGuns/PumpShotgun/ZarimanPumpShotgun".to_owned(),
            ]
        );
    }
}
