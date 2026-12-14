//! WFHelper-style `World → Dailies` view:
//! - 2-column collapsible card layout (Left: Daily, Nightwave, Alerts; Right: Weekly, Vendors)
//! - Auto-completed tasks derived from DE Inventory Baseline with read-only auto-floor
//! - High-density flat rows with 1px dividers, square checkboxes, steppers, urgency countdowns,
//!   inline expandable drawers, external Warframe Wiki links, Search, and Customize mode
//! - Intentionally omits boxed standing/level pills while retaining Nightwave header standing
//!   and plain-text partial progress counters.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_kit::assets::IconName;
use warmon_app::{AppCommand, CatalogState, InventoryState, WorldState};
use warmon_domain::{
    BUILTIN_CHECKLIST_TASKS, CalendarDay, CalendarEventKind, CatalogItem, ChecklistGroup,
    ChecklistPeriod, ChecklistUserPeriod, InternalPath, TENET_MELEE_STOCK, VendorWeaponOffering,
    bird3_shard_color, coda_batch_at, coda_batch_weapons, coda_reset_at_ms, daily_reset_at_ms,
    expiry_window_key, reset_window_key, tenet_reset_at_ms, upcoming_calendar_days,
    weekly_reset_at_ms,
};

use crate::components::{
    InspectorTarget, format_int, game_icon, item_artwork, progress_bar, ui_icon,
};
use crate::shell::ShellRoot;
use crate::theme::{HexColor, WarMonTheme};
use crate::views::WorldViewState;

const URGENT_MS: u64 = 60 * 60_000;
const CRITICAL_MS: u64 = 10 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VendorDrawerKind {
    Tenet,
    Coda,
}

#[derive(Debug, Clone)]
struct DrawerItemCard {
    name: String,
    internal_path: Option<InternalPath>,
    category: String,
    owned: bool,
    subsumed: bool,
}

enum DailiesRow {
    Subheader {
        label: &'static str,
        group: ChecklistGroup,
    },
    Task(Box<TaskRowData>),
}

struct TaskRowData {
    id: String,
    label: String,
    detail: Option<String>,
    group: ChecklistGroup,
    period: ChecklistPeriod,
    period_key: Option<String>,
    count: u32,
    target: u32,
    done: bool,
    auto: bool,
    auto_count: u32,
    progress: Option<(u32, u32)>,
    hidden: bool,
    custom: bool,
    dynamic: bool,
    retimeable: bool,
    wiki: Option<&'static str>,
    expiry_ms: Option<u64>,
    lines: Vec<String>,
    item_cards: Vec<DrawerItemCard>,
    vendor: Option<VendorDrawerKind>,
    calendar: Vec<CalendarDay>,
}

impl DailiesRow {
    fn group(&self) -> ChecklistGroup {
        match self {
            Self::Subheader { group, .. } => *group,
            Self::Task(t) => t.group,
        }
    }

    fn is_task(&self) -> bool {
        matches!(self, Self::Task(_))
    }
}

/// Format countdown concisely like WFHelper (`6d 6h`, `23h 37m 8s`, `42m 5s`).
fn format_dailies_countdown(expiry_ms: u64, now_sec: u64) -> String {
    let exp_sec = expiry_ms / 1_000;
    if exp_sec <= now_sec {
        return "0s".to_owned();
    }
    let rem = exp_sec - now_sec;
    let days = rem / 86_400;
    let hours = (rem % 86_400) / 3_600;
    let mins = (rem % 3_600) / 60;
    let secs = rem % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m {secs}s")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

fn build_wiki_url(page: &str) -> String {
    let encoded = page.replace(' ', "_").replace('\'', "%27");
    format!("https://wiki.warframe.com/w/{encoded}")
}

fn resolve_catalog_by_name<'a>(
    catalog: &'a CatalogState,
    by_lower: &HashMap<String, &'a CatalogItem>,
    name: &str,
) -> Option<&'a CatalogItem> {
    let key = name.trim().to_ascii_lowercase();
    if let Some(&item) = by_lower.get(&key) {
        return Some(item);
    }
    catalog
        .items
        .iter()
        .find(|it| it.name_en.eq_ignore_ascii_case(name.trim()))
}

fn build_ownership_sets(inv: &InventoryState) -> (HashSet<String>, HashSet<String>) {
    let mut owned = HashSet::new();
    for h in &inv.holdings {
        owned.insert(h.internal_path.as_str().to_owned());
    }
    let mut subsumed = HashSet::new();
    for m in &inv.mastery_xp {
        if m.helminth_subsumed {
            subsumed.insert(m.internal_path.as_str().to_owned());
        }
    }
    (owned, subsumed)
}

#[allow(clippy::too_many_arguments)]
pub fn render_dailies_view(
    state: &WorldState,
    inventory: &InventoryState,
    catalog: &CatalogState,
    view_state: &WorldViewState,
    search_slot: AnyElement,
    custom_input_slot: AnyElement,
    now_sec: u64,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> (AnyElement, Vec<String>) {
    let now_ms = now_sec.saturating_mul(1_000);
    let snap = &state.snapshot;
    let tracker = &state.dailies;
    let auto = &state.auto_dailies;
    let has_live_world = snap.source != "offline-math";

    let (owned_paths, subsumed_paths) = build_ownership_sets(inventory);
    let mut catalog_by_lower: HashMap<String, &CatalogItem> =
        HashMap::with_capacity(catalog.items.len());
    for item in catalog.items.iter() {
        catalog_by_lower
            .entry(item.name_en.to_ascii_lowercase())
            .or_insert(item);
    }

    let resolve_cards_from_names = |names: &[String]| -> Vec<DrawerItemCard> {
        names
            .iter()
            .map(|name| {
                if let Some(cat) = resolve_catalog_by_name(catalog, &catalog_by_lower, name) {
                    let p = cat.internal_path.as_str();
                    DrawerItemCard {
                        name: cat.name_en.clone(),
                        internal_path: Some(cat.internal_path.clone()),
                        category: cat.category.clone(),
                        owned: owned_paths.contains(p),
                        subsumed: subsumed_paths.contains(p),
                    }
                } else {
                    DrawerItemCard {
                        name: name.clone(),
                        internal_path: None,
                        category: "Equipment".to_owned(),
                        owned: false,
                        subsumed: false,
                    }
                }
            })
            .collect()
    };

    let mut rows: Vec<DailiesRow> = Vec::with_capacity(64);

    // 1. Built-in Checklist Tasks (27).
    for def in BUILTIN_CHECKLIST_TASKS {
        let period = tracker.effective_builtin_period(def);
        let group = tracker.effective_builtin_group(def);
        let period_key = reset_window_key(period, now_ms, snap);
        let auto_task = auto.tasks.get(def.id);
        let auto_count = auto_task.map_or(0, |a| a.count);
        let manual = tracker.manual_count(def.id, period_key.as_deref(), now_ms);
        let count = manual.max(auto_count);
        let target = def.target;

        let mut detail: Option<String> = None;
        let mut expiry_ms: Option<u64> = None;
        let mut lines: Vec<String> = Vec::new();
        let mut item_cards: Vec<DrawerItemCard> = Vec::new();
        let mut vendor: Option<VendorDrawerKind> = None;
        let mut calendar: Vec<CalendarDay> = Vec::new();

        match def.id {
            "sortie" => {
                if let Some(ref s) = snap.sortie {
                    if !s.boss.is_empty() {
                        detail = Some(format!("Boss: {}", s.boss));
                    }
                    lines.clone_from(&s.missions);
                    if s.expiry_ms > 0 {
                        expiry_ms = Some(s.expiry_ms);
                    }
                }
            }
            "archonHunt" => {
                if let Some(ref ah) = snap.archon_hunt {
                    let mut parts = Vec::new();
                    if !ah.boss.is_empty() {
                        parts.push(format!("Boss: {}", ah.boss));
                    }
                    if !ah.shard_color.is_empty() {
                        parts.push(format!("{} Archon Shard this week", ah.shard_color));
                    }
                    if !parts.is_empty() {
                        detail = Some(parts.join(" - "));
                    }
                    lines.clone_from(&ah.missions);
                    if ah.expiry_ms > 0 {
                        expiry_ms = Some(ah.expiry_ms);
                    }
                }
            }
            "circuitNormal" => {
                if let Some(ref c) = snap.circuit
                    && !c.normal_warframes.is_empty()
                {
                    detail = Some(c.normal_warframes.join(" - "));
                    item_cards = resolve_cards_from_names(&c.normal_warframes);
                }
            }
            "circuitSteelPath" => {
                if let Some(ref c) = snap.circuit
                    && !c.steel_path_incarnons.is_empty()
                {
                    detail = Some(c.steel_path_incarnons.join(" - "));
                    item_cards = resolve_cards_from_names(&c.steel_path_incarnons);
                }
            }
            "descendiaNormal" | "descendiaSteelPath" => {
                if let Some(ref d) = snap.descents
                    && d.expiry_ms > 0
                {
                    expiry_ms = Some(d.expiry_ms);
                }
            }
            "calendar1999" => {
                if let Some(ref cal) = snap.calendar_season {
                    if !cal.season.is_empty() {
                        detail = Some(cal.season.clone());
                    }
                    if cal.expiry_ms > 0 {
                        expiry_ms = Some(cal.expiry_ms);
                    }
                    calendar = upcoming_calendar_days(&cal.days, now_ms);
                }
            }
            "steelPathHonors" => {
                if !snap.steel_path_honor.is_empty() {
                    let cost = if snap.steel_path_cost > 0 {
                        snap.steel_path_cost
                    } else {
                        150
                    };
                    detail = Some(format!(
                        "{} - {} Steel Essence",
                        snap.steel_path_honor, cost
                    ));
                }
                if snap.steel_path_expiry_ms > 0 {
                    expiry_ms = Some(snap.steel_path_expiry_ms);
                }
            }
            "bird3" => {
                detail = Some(format!(
                    "{} Archon Shard this week",
                    bird3_shard_color(now_ms)
                ));
            }
            "tenetMelee" => {
                expiry_ms = Some(tenet_reset_at_ms(now_ms));
                vendor = Some(VendorDrawerKind::Tenet);
            }
            "codaWeapons" => {
                detail = Some(format!("Batch {}", coda_batch_at(now_ms)));
                expiry_ms = Some(coda_reset_at_ms(now_ms));
                vendor = Some(VendorDrawerKind::Coda);
            }
            "baro" => {
                if let Some(ref b) = snap.baro {
                    let here = now_ms >= b.activation_ms && now_ms < b.expiry_ms;
                    let mut parts = Vec::new();
                    if !b.location.is_empty() {
                        if here {
                            parts.push(format!("Here at {}", b.location));
                        } else {
                            parts.push(format!("Next stop {}", b.location));
                        }
                    }
                    if here && !b.inventory.is_empty() {
                        parts.push(format!("{} offers", b.inventory.len()));
                    }
                    if !parts.is_empty() {
                        detail = Some(parts.join(" - "));
                    }
                    let exp = if here { b.expiry_ms } else { b.activation_ms };
                    if exp > 0 {
                        expiry_ms = Some(exp);
                    }
                }
            }
            "varzia" => {
                if let Some(ref vz) = snap.varzia {
                    let here =
                        now_ms >= vz.activation_ms && (vz.expiry_ms == 0 || now_ms < vz.expiry_ms);
                    if here && !vz.inventory.is_empty() {
                        detail = Some(format!("{} offers", vz.inventory.len()));
                        item_cards = vz
                            .inventory
                            .iter()
                            .map(|it| {
                                let p = it.internal_path.as_str();
                                let cat = catalog.lookup_item(p);
                                DrawerItemCard {
                                    name: cat
                                        .map(|c| c.name_en.clone())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or_else(|| it.item_name.clone()),
                                    internal_path: Some(it.internal_path.clone()),
                                    category: cat.map_or_else(
                                        || "PrimePart".to_owned(),
                                        |c| c.category.clone(),
                                    ),
                                    owned: owned_paths.contains(p),
                                    subsumed: subsumed_paths.contains(p),
                                }
                            })
                            .collect();
                    }
                    let exp = if here { vz.expiry_ms } else { vz.activation_ms };
                    if exp > 0 {
                        expiry_ms = Some(exp);
                    }
                }
            }
            "darvo" => {
                if let Some(ref d) = snap.darvo {
                    let mut parts = Vec::new();
                    if !d.item_name.is_empty() {
                        parts.push(d.item_name.clone());
                    }
                    if d.sale_price > 0 {
                        parts.push(format!("{}p (-{}%)", d.sale_price, d.discount_pct));
                    }
                    if d.total_stock > 0 {
                        parts.push(format!("{}/{} sold", d.sold, d.total_stock));
                    }
                    if !parts.is_empty() {
                        detail = Some(parts.join(" - "));
                    }
                    if d.expiry_ms > 0 {
                        expiry_ms = Some(d.expiry_ms);
                    }
                    if let Some(ref path) = d.internal_path {
                        let p = path.as_str();
                        let cat = catalog.lookup_item(p);
                        item_cards.push(DrawerItemCard {
                            name: cat
                                .map(|c| c.name_en.clone())
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| d.item_name.clone()),
                            internal_path: Some(path.clone()),
                            category: cat
                                .map_or_else(|| "Equipment".to_owned(), |c| c.category.clone()),
                            owned: owned_paths.contains(p),
                            subsumed: subsumed_paths.contains(p),
                        });
                    }
                }
            }
            _ => {}
        }

        if detail.is_none() {
            detail = auto_task.and_then(|a| a.detail.clone());
        }

        rows.push(DailiesRow::Task(Box::new(TaskRowData {
            id: def.id.to_owned(),
            label: def.label.to_owned(),
            detail,
            group,
            period,
            period_key,
            count,
            target,
            done: count >= target,
            auto: auto_count >= target,
            auto_count,
            progress: auto_task.and_then(|a| a.progress),
            hidden: tracker.hidden.contains(def.id),
            custom: false,
            dynamic: false,
            retimeable: matches!(period, ChecklistPeriod::Daily | ChecklistPeriod::Weekly)
                && def.group_override.is_none(),
            wiki: def.wiki,
            expiry_ms,
            lines,
            item_cards,
            vendor,
            calendar,
        })));
    }

    // 2. Custom Checklist Tasks.
    for ct in &tracker.custom {
        let period: ChecklistPeriod = ct.period.into();
        let group = match ct.period {
            ChecklistUserPeriod::Daily => ChecklistGroup::Daily,
            ChecklistUserPeriod::Weekly => ChecklistGroup::Weekly,
        };
        let period_key = reset_window_key(period, now_ms, snap);
        let count = tracker.manual_count(&ct.id, period_key.as_deref(), now_ms);
        rows.push(DailiesRow::Task(Box::new(TaskRowData {
            id: ct.id.clone(),
            label: ct.label.clone(),
            detail: None,
            group,
            period,
            period_key,
            count,
            target: ct.target,
            done: count >= ct.target,
            auto: false,
            auto_count: 0,
            progress: None,
            hidden: tracker.hidden.contains(&ct.id),
            custom: true,
            dynamic: false,
            retimeable: true,
            wiki: None,
            expiry_ms: None,
            lines: Vec::new(),
            item_cards: Vec::new(),
            vendor: None,
            calendar: Vec::new(),
        })));
    }

    // 3. Dynamic Nightwave Acts (ordered Daily -> Weekly -> Elite Weekly).
    if let Some(ref nw) = snap.nightwave
        && !nw.active_acts.is_empty()
    {
        let mut ordered = nw.active_acts.clone();
        ordered.sort_by_key(|a| {
            if a.is_daily {
                0u8
            } else if a.is_elite {
                2u8
            } else {
                1u8
            }
        });
        let mut last_hdr: Option<&'static str> = None;
        for act in ordered {
            let hdr = if act.is_daily {
                "DAILY ACTS"
            } else if act.is_elite {
                "ELITE WEEKLY ACTS"
            } else {
                "WEEKLY ACTS"
            };
            if last_hdr != Some(hdr) {
                last_hdr = Some(hdr);
                rows.push(DailiesRow::Subheader {
                    label: hdr,
                    group: ChecklistGroup::Nightwave,
                });
            }
            let id = format!("nw:{}", act.id);
            let period_key = expiry_window_key("nw", Some(act.expiry_ms));
            let auto_task = auto.tasks.get(&id);
            let auto_count = auto_task.map_or(0, |a| a.count);
            let manual = tracker.manual_count(&id, period_key.as_deref(), now_ms);
            let count = manual.max(auto_count);
            let detail = if act.description.is_empty() {
                "Objective unavailable".to_owned()
            } else {
                act.description.clone()
            };
            rows.push(DailiesRow::Task(Box::new(TaskRowData {
                id,
                label: act.title,
                detail: Some(detail),
                group: ChecklistGroup::Nightwave,
                period: ChecklistPeriod::Weekly,
                period_key,
                count,
                target: 1,
                done: count >= 1,
                auto: auto_count >= 1,
                auto_count,
                progress: auto_task.and_then(|a| a.progress),
                hidden: false,
                custom: false,
                dynamic: true,
                retimeable: false,
                wiki: None,
                expiry_ms: (act.expiry_ms > 0).then_some(act.expiry_ms),
                lines: Vec::new(),
                item_cards: Vec::new(),
                vendor: None,
                calendar: Vec::new(),
            })));
        }
    }

    // 4. Dynamic Alerts.
    for alert in &snap.alerts {
        let id = format!("alert:{}", alert.id);
        let period_key = expiry_window_key("alert", Some(alert.expiry_ms));
        let auto_task = auto.tasks.get(&id);
        let auto_count = auto_task.map_or(0, |a| a.count);
        let manual = tracker.manual_count(&id, period_key.as_deref(), now_ms);
        let count = manual.max(auto_count);

        let mut rewards: Vec<String> = alert
            .items
            .iter()
            .map(|it| {
                if it.count > 1 {
                    format!("{}x {}", it.count, it.name)
                } else {
                    it.name.clone()
                }
            })
            .collect();
        if alert.credits > 0 {
            rewards.push(format!("{} Credits", format_int(alert.credits)));
        }

        rows.push(DailiesRow::Task(Box::new(TaskRowData {
            id,
            label: format!("{} - {}", alert.mission, alert.node),
            detail: (!rewards.is_empty()).then(|| rewards.join(" - ")),
            group: ChecklistGroup::Alerts,
            period: ChecklistPeriod::Daily,
            period_key,
            count,
            target: 1,
            done: count >= 1,
            auto: auto_count >= 1,
            auto_count,
            progress: None,
            hidden: false,
            custom: false,
            dynamic: true,
            retimeable: false,
            wiki: None,
            expiry_ms: (alert.expiry_ms > 0).then_some(alert.expiry_ms),
            lines: Vec::new(),
            item_cards: Vec::new(),
            vendor: None,
            calendar: Vec::new(),
        })));
    }

    let query = view_state.dailies_search_query.trim().to_ascii_lowercase();
    let editing = view_state.dailies_editing;
    let mut needed_icons: Vec<String> = Vec::new();

    // Build section renderer closure.
    let render_section = |group: ChecklistGroup,
                          needed_icons: &mut Vec<String>,
                          cx: &mut Context<ShellRoot>|
     -> Option<AnyElement> {
        let sec_key = group.section_key();
        let sec_hidden_id = format!("section:{sec_key}");
        let section_hidden = tracker.hidden.contains(&sec_hidden_id);
        if section_hidden && !editing {
            return None;
        }

        let mut visible: Vec<&DailiesRow> = rows
            .iter()
            .filter(|r| r.group() == group)
            .filter(|r| match r {
                DailiesRow::Subheader { .. } => true,
                DailiesRow::Task(t) => {
                    (editing || !t.hidden) && task_matches_query(t, &query, now_ms)
                }
            })
            .collect();

        // Drop stray subheaders that have no following task.
        let mut cleaned: Vec<&DailiesRow> = Vec::with_capacity(visible.len());
        for i in 0..visible.len() {
            if visible[i].is_task() || visible.get(i + 1).is_some_and(|n| n.is_task()) {
                cleaned.push(visible[i]);
            }
        }
        visible = cleaned;
        if visible.is_empty() {
            return None;
        }

        // Group progress stats (all non-hidden tasks in group, matching WFHelper).
        let (done_cnt, total_cnt) = rows.iter().fold((0usize, 0usize), |(d, tot), r| {
            if let DailiesRow::Task(t) = r
                && t.group == group
                && !t.hidden
            {
                (d + usize::from(t.done), tot + 1)
            } else {
                (d, tot)
            }
        });
        let pct = if total_cnt > 0 {
            done_cnt as f32 / total_cnt as f32
        } else {
            0.0
        };

        let reset_text: Option<String> = match group {
            ChecklistGroup::Daily => Some(format!(
                "Resets in {}",
                format_dailies_countdown(daily_reset_at_ms(now_ms), now_sec)
            )),
            ChecklistGroup::Weekly => Some(format!(
                "Resets in {}",
                format_dailies_countdown(weekly_reset_at_ms(now_ms), now_sec)
            )),
            ChecklistGroup::Nightwave => snap.nightwave.as_ref().map(|nw| {
                let ends = format!(
                    "Season {} ends in {}",
                    nw.season,
                    format_dailies_countdown(nw.expiry_ms, now_sec)
                );
                if let Some(st) = auto.nightwave_season_standing {
                    format!("{ends} · {} standing earned", format_int(st))
                } else {
                    ends
                }
            }),
            ChecklistGroup::Vendors | ChecklistGroup::Alerts => None,
        };

        let collapsed_key = format!("dailies-{sec_key}");
        let is_collapsed = tracker.collapsed.contains(&collapsed_key);
        let collapsed_key_click = collapsed_key.clone();

        // Collapsible section title bar (`▼ Daily`, `▼ Weekly`, ...).
        let header_btn = div()
            .id(format!("dailies-sec-hdr-{sec_key}"))
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .pb(px(6.0))
            .on_click(cx.listener(move |this, _, _, _| {
                this.dispatch(AppCommand::ToggleDailySectionCollapsed {
                    section: collapsed_key_click.clone(),
                });
            }))
            .child(ui_icon(
                if is_collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                },
                12.0,
                theme.palette.muted,
            ))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .child(group.title()),
            );

        let mut wrapper = div()
            .flex()
            .flex_col()
            .when(section_hidden, |d| d.opacity(0.48))
            .child(header_btn);

        if is_collapsed {
            return Some(wrapper.into_any_element());
        }

        // Card container.
        let mut card_head = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .px(px(12.0))
            .py(px(7.0))
            .bg(theme.bg_deep().with_alpha(0.55))
            .border_b_1()
            .border_color(theme.hairline_border())
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if total_cnt > 0 && done_cnt == total_cnt {
                        theme.palette.primary.to_gpui_rgb()
                    } else {
                        theme.palette.muted.to_gpui_rgb()
                    })
                    .child(format!("{done_cnt}/{total_cnt}")),
            )
            .child(div().flex_1().min_w(px(32.0)).child(progress_bar(
                pct,
                theme.palette.primary,
                theme.palette.elevated,
                3.0,
            )));

        if let Some(rt) = reset_text {
            card_head = card_head.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(rt),
            );
        }

        if editing && matches!(group, ChecklistGroup::Nightwave | ChecklistGroup::Alerts) {
            let hide_sec_id = sec_hidden_id.clone();
            card_head = card_head.child(
                square_action_btn(
                    format!("dailies-hide-sec-{sec_key}"),
                    if section_hidden {
                        IconName::Plus
                    } else {
                        IconName::X
                    },
                    theme.palette.muted,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, _| {
                    this.dispatch(AppCommand::ToggleDailyHidden {
                        id: hide_sec_id.clone(),
                    });
                })),
            );
        }

        let mut card = div()
            .flex()
            .flex_col()
            .rounded(px(8.0))
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .overflow_hidden()
            .child(card_head);

        let mut first_row_in_card = true;
        for row in visible {
            match row {
                DailiesRow::Subheader { label, .. } => {
                    let mut sh = div()
                        .px(px(12.0))
                        .py(px(5.0))
                        .bg(theme.bg_deep().with_alpha(0.32))
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(*label);
                    if !first_row_in_card {
                        sh = sh.border_t_1().border_color(theme.hairline_border());
                    }
                    first_row_in_card = false;
                    card = card.child(sh);
                }
                DailiesRow::Task(t) => {
                    let is_expanded = view_state.dailies_expanded.contains(&t.id);
                    let row_el = render_task_row(
                        t,
                        first_row_in_card,
                        editing,
                        is_expanded,
                        now_sec,
                        now_ms,
                        theme,
                        cx,
                    );
                    first_row_in_card = false;
                    card = card.child(row_el);

                    if is_expanded
                        && let Some(drawer_el) = render_task_drawer(
                            t,
                            snap,
                            catalog,
                            &catalog_by_lower,
                            &owned_paths,
                            &subsumed_paths,
                            now_sec,
                            now_ms,
                            theme,
                            needed_icons,
                            cx,
                        )
                    {
                        card = card.child(drawer_el);
                    }
                }
            }
        }

        wrapper = wrapper.child(card);
        Some(wrapper.into_any_element())
    };

    // Build top toolbar (status hint + hidden count + Reset Defaults + Search + Customize).
    let hint_text = if !has_live_world {
        "Awaiting live world data — clock-driven tasks stay active."
    } else if auto.has_inventory {
        "Auto-tracked from your inventory — manual ticks apply to untracked tasks."
    } else {
        "Manual checklist — link an Inventory source in Settings to auto-complete tasks."
    };

    let mut toolbar_right = div().flex().flex_row().items_center().gap(px(8.0));
    if editing && !tracker.hidden.is_empty() {
        toolbar_right = toolbar_right.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(format!("{} hidden", tracker.hidden.len())),
        );
    }
    if editing {
        toolbar_right = toolbar_right.child(
            div()
                .id("dailies-reset-defaults")
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(theme.palette.elevated.to_gpui_rgb())
                .border_1()
                .border_color(theme.hairline_border())
                .hover(|s| s.border_color(theme.strong_border()))
                .text_xs()
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .on_click(cx.listener(|this, _, _, _| {
                    this.dispatch(AppCommand::ResetDailyCustomization);
                }))
                .child("Reset Defaults"),
        );
    }
    toolbar_right = toolbar_right
        .child(div().w(px(210.0)).child(search_slot))
        .child(
            div()
                .id("dailies-customize-toggle")
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(if editing {
                    theme.palette.primary.with_alpha(0.18)
                } else {
                    theme.palette.elevated.to_hsla()
                })
                .border_1()
                .border_color(if editing {
                    theme.strong_border()
                } else {
                    theme.hairline_border()
                })
                .hover(|s| s.border_color(theme.strong_border()))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if editing {
                    theme.palette.primary.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.view_states.world.dailies_editing =
                        !this.view_states.world.dailies_editing;
                    cx.notify();
                }))
                .child(if editing { "Done" } else { "Customize" }),
        );

    let toolbar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(hint_text),
        )
        .child(toolbar_right);

    // 2-Column Layout: Left (Daily, Nightwave, Alerts), Right (Weekly, Vendors).
    let mut left_col = div()
        .flex_1()
        .min_w(px(360.0))
        .flex()
        .flex_col()
        .gap(px(16.0));
    for g in [
        ChecklistGroup::Daily,
        ChecklistGroup::Nightwave,
        ChecklistGroup::Alerts,
    ] {
        if let Some(sec) = render_section(g, &mut needed_icons, cx) {
            left_col = left_col.child(sec);
        }
    }

    let mut right_col = div()
        .flex_1()
        .min_w(px(360.0))
        .flex()
        .flex_col()
        .gap(px(16.0));
    for g in [ChecklistGroup::Weekly, ChecklistGroup::Vendors] {
        if let Some(sec) = render_section(g, &mut needed_icons, cx) {
            right_col = right_col.child(sec);
        }
    }

    let columns = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_start()
        .gap(px(20.0))
        .child(left_col)
        .child(right_col);

    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(toolbar)
        .child(columns);

    // Add Custom Task bar when Customize mode is active.
    if editing {
        let draft_period = view_state.dailies_draft_period;
        let can_add = !view_state.dailies_draft_label.trim().is_empty();
        let add_bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
            .child(div().w(px(240.0)).child(custom_input_slot))
            .child(
                div()
                    .id("dailies-draft-period")
                    .cursor_pointer()
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| s.border_color(theme.strong_border()))
                    .text_xs()
                    .text_color(theme.palette.foreground.to_gpui_rgb())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view_states.world.dailies_draft_period = match draft_period {
                            ChecklistUserPeriod::Daily => ChecklistUserPeriod::Weekly,
                            ChecklistUserPeriod::Weekly => ChecklistUserPeriod::Daily,
                        };
                        cx.notify();
                    }))
                    .child(match draft_period {
                        ChecklistUserPeriod::Daily => "Daily",
                        ChecklistUserPeriod::Weekly => "Weekly",
                    }),
            )
            .child(
                div()
                    .id("dailies-add-custom")
                    .when(can_add, gpui::Styled::cursor_pointer)
                    .when(!can_add, |d| d.opacity(0.45))
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(theme.palette.primary.with_alpha(0.18))
                    .border_1()
                    .border_color(theme.strong_border())
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.palette.primary.to_gpui_rgb())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.submit_custom_daily(window, cx);
                    }))
                    .child("Add Task"),
            );
        root = root.child(add_bar);
    }

    (root.into_any_element(), needed_icons)
}

#[allow(clippy::too_many_arguments)]
fn render_task_row(
    t: &TaskRowData,
    first_in_card: bool,
    editing: bool,
    is_expanded: bool,
    now_sec: u64,
    now_ms: u64,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let locked = t.period_key.is_none() && !t.custom;
    let check_disabled = t.auto || locked;
    let id_toggle = t.id.clone();
    let pk_toggle = t.period_key.clone();
    let next_count = if t.done { 0 } else { t.target };

    // Square checkbox (glowing accent border when auto-completed).
    let checkbox = div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(15.0))
        .rounded(px(3.0))
        .bg(if t.done {
            if t.auto {
                theme.palette.primary.with_alpha(0.92)
            } else {
                theme.palette.accent.with_alpha(0.85)
            }
        } else {
            theme.bg_deep().to_hsla()
        })
        .border_1()
        .border_color(if t.auto {
            theme.palette.primary.to_hsla()
        } else if t.done {
            theme.palette.accent.to_hsla()
        } else {
            theme.strong_border()
        })
        .when(locked && !t.auto, |d| d.opacity(0.4))
        .child(if t.done {
            ui_icon(IconName::Check, 11.0, theme.bg_deep())
        } else {
            div().into_any_element()
        });

    let mut text_stack = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if t.done {
                    theme.palette.muted.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .when(t.done, gpui::Styled::line_through)
                .child(t.label.clone()),
        );
    if let Some(ref detail) = t.detail {
        text_stack = text_stack.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.with_alpha(0.85))
                .child(detail.clone()),
        );
    }

    let mut label_area = div()
        .id(format!("dailies-toggle-{}", t.id))
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .when(!check_disabled, gpui::Styled::cursor_pointer)
        .child(checkbox)
        .child(text_stack);

    if !check_disabled {
        label_area = label_area.on_click(cx.listener(move |this, _, _, _| {
            this.dispatch(AppCommand::SetDailyCount {
                id: id_toggle.clone(),
                period_key: pk_toggle.clone(),
                count: next_count,
            });
        }));
    }

    let mut right = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.0));

    // Plain muted text partial progress for Nightwave acts (NOT a pill).
    if let Some((cur, req)) = t.progress
        && !t.done
    {
        right = right.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child(format!("{cur}/{req}")),
        );
    }

    // Multi-count stepper (`- 0/5 +`).
    if t.target > 1 {
        let dec_disabled = locked || t.count <= t.auto_count;
        let inc_disabled = locked || t.count >= t.target;
        let id_dec = t.id.clone();
        let pk_dec = t.period_key.clone();
        let val_dec = t.count.saturating_sub(1).max(t.auto_count);
        let id_inc = t.id.clone();
        let pk_inc = t.period_key.clone();
        let val_inc = t.count.saturating_add(1).min(t.target);

        let mut dec_btn = square_action_btn(
            format!("dailies-dec-{}", t.id),
            IconName::Minus,
            theme.palette.muted,
            theme,
        );
        if dec_disabled {
            dec_btn = dec_btn.opacity(0.35);
        } else {
            dec_btn = dec_btn.on_click(cx.listener(move |this, _, _, _| {
                this.dispatch(AppCommand::SetDailyCount {
                    id: id_dec.clone(),
                    period_key: pk_dec.clone(),
                    count: val_dec,
                });
            }));
        }

        let mut inc_btn = square_action_btn(
            format!("dailies-inc-{}", t.id),
            IconName::Plus,
            theme.palette.muted,
            theme,
        );
        if inc_disabled {
            inc_btn = inc_btn.opacity(0.35);
        } else {
            inc_btn = inc_btn.on_click(cx.listener(move |this, _, _, _| {
                this.dispatch(AppCommand::SetDailyCount {
                    id: id_inc.clone(),
                    period_key: pk_inc.clone(),
                    count: val_inc,
                });
            }));
        }

        right = right.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(dec_btn)
                .child(
                    div()
                        .min_w(px(30.0))
                        .flex()
                        .justify_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.palette.foreground.to_gpui_rgb())
                        .child(format!("{}/{}", t.count, t.target)),
                )
                .child(inc_btn),
        );
    }

    // Per-row countdown timer with urgency coloring (<1h warn, <10m crit).
    if let Some(exp_ms) = t.expiry_ms {
        let left_ms = exp_ms.saturating_sub(now_ms);
        let time_col = if left_ms < CRITICAL_MS {
            theme.palette.danger
        } else if left_ms < URGENT_MS {
            theme.palette.warning
        } else {
            theme.palette.muted
        };
        right = right.child(
            div()
                .min_w(px(48.0))
                .flex()
                .justify_end()
                .text_xs()
                .text_color(time_col.to_gpui_rgb())
                .child(format_dailies_countdown(exp_ms, now_sec)),
        );
    }

    // Expand toggle button (`▶` / `▼`) for rich rows.
    let expandable = !t.lines.is_empty()
        || !t.item_cards.is_empty()
        || t.vendor.is_some()
        || !t.calendar.is_empty();
    if expandable {
        let id_exp = t.id.clone();
        right = right.child(
            square_action_btn(
                format!("dailies-exp-{}", t.id),
                if is_expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                theme.palette.muted,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.view_states.world.dailies_expanded.remove(&id_exp) {
                    this.view_states
                        .world
                        .dailies_expanded
                        .insert(id_exp.clone());
                }
                cx.notify();
            })),
        );
    }

    // External Warframe Wiki link button (`↗`).
    if let Some(wiki_page) = t.wiki {
        let url = build_wiki_url(wiki_page);
        right = right.child(
            square_action_btn(
                format!("dailies-wiki-{}", t.id),
                IconName::ExternalLink,
                theme.palette.muted,
                theme,
            )
            .on_click(cx.listener(move |_this, _, _, cx| {
                cx.open_url(&url);
            })),
        );
    }

    // Customize-mode controls.
    if editing && !t.dynamic {
        if t.retimeable {
            let id_per = t.id.clone();
            let next_period = match t.period {
                ChecklistPeriod::Daily => ChecklistUserPeriod::Weekly,
                _ => ChecklistUserPeriod::Daily,
            };
            right = right.child(
                div()
                    .id(format!("dailies-period-{}", t.id))
                    .cursor_pointer()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .hover(|s| s.border_color(theme.strong_border()))
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.dispatch(AppCommand::SetDailyPeriod {
                            id: id_per.clone(),
                            period: next_period,
                        });
                    }))
                    .child(if t.period == ChecklistPeriod::Daily {
                        "Daily"
                    } else {
                        "Weekly"
                    }),
            );
        }

        let id_hide = t.id.clone();
        right = right.child(
            square_action_btn(
                format!("dailies-hide-{}", t.id),
                if t.hidden {
                    IconName::Plus
                } else {
                    IconName::X
                },
                theme.palette.muted,
                theme,
            )
            .on_click(cx.listener(move |this, _, _, _| {
                this.dispatch(AppCommand::ToggleDailyHidden {
                    id: id_hide.clone(),
                });
            })),
        );

        if t.custom {
            let id_tdec = t.id.clone();
            let id_tinc = t.id.clone();
            let t_dec = t.target.saturating_sub(1).max(1);
            let t_inc = t.target.saturating_add(1).min(99);
            let id_rm = t.id.clone();
            right = right
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            square_action_btn(
                                format!("dailies-tdec-{}", t.id),
                                IconName::Minus,
                                theme.palette.muted,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, _| {
                                    this.dispatch(AppCommand::SetDailyTarget {
                                        id: id_tdec.clone(),
                                        target: t_dec,
                                    });
                                },
                            )),
                        )
                        .child(
                            div()
                                .px(px(4.0))
                                .text_xs()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child(format!("x{}", t.target)),
                        )
                        .child(
                            square_action_btn(
                                format!("dailies-tinc-{}", t.id),
                                IconName::Plus,
                                theme.palette.muted,
                                theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, _| {
                                    this.dispatch(AppCommand::SetDailyTarget {
                                        id: id_tinc.clone(),
                                        target: t_inc,
                                    });
                                },
                            )),
                        ),
                )
                .child(
                    square_action_btn(
                        format!("dailies-rm-{}", t.id),
                        IconName::X,
                        theme.palette.danger,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.dispatch(AppCommand::RemoveCustomDaily { id: id_rm.clone() });
                    })),
                );
        }
    }

    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(7.0))
        .hover(|s| s.bg(theme.palette.primary.with_alpha(0.04)))
        .when(t.hidden, |d| d.opacity(0.45))
        .child(label_area)
        .child(right);

    if !first_in_card {
        row = row.border_t_1().border_color(theme.hairline_border());
    }
    row.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_task_drawer(
    t: &TaskRowData,
    snap: &warmon_domain::WorldStateSnapshot,
    catalog: &CatalogState,
    catalog_by_lower: &HashMap<String, &CatalogItem>,
    owned_paths: &HashSet<String>,
    subsumed_paths: &HashSet<String>,
    now_sec: u64,
    now_ms: u64,
    theme: &WarMonTheme,
    needed_icons: &mut Vec<String>,
    cx: &mut Context<ShellRoot>,
) -> Option<AnyElement> {
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .pl(px(36.0))
        .pr(px(12.0))
        .pb(px(10.0))
        .pt(px(2.0));
    let mut has_content = false;

    // 1. Mission lines (Sortie, Archon Hunt).
    if !t.lines.is_empty() {
        has_content = true;
        let mut ul = div().flex().flex_col().gap(px(3.0));
        for line in &t.lines {
            ul = ul.child(
                div()
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(line.clone()),
            );
        }
        body = body.child(ul);
    }

    // 2. Clickable official-art item strip (Circuit Normal/SP, Varzia, Darvo).
    if !t.item_cards.is_empty() {
        has_content = true;
        let mut strip = div().flex().flex_row().flex_wrap().gap(px(8.0));
        for (idx, card) in t.item_cards.iter().enumerate() {
            if let Some(ref p) = card.internal_path
                && catalog.local_icon_for(p.as_str()).is_none()
            {
                needed_icons.push(p.as_str().to_owned());
            }
            strip = strip.child(render_item_icon_card(
                format!("dailies-card-{}-{idx}", t.id),
                card,
                None,
                catalog,
                theme,
                cx,
            ));
        }
        body = body.child(strip);
    }

    // 3. Tenet / Coda adversary vendor strip with live Wiki element & % bonuses.
    if let Some(vendor_kind) = t.vendor {
        has_content = true;
        let names: &[&str] = match vendor_kind {
            VendorDrawerKind::Tenet => &TENET_MELEE_STOCK,
            VendorDrawerKind::Coda => coda_batch_weapons(now_ms),
        };
        let rotates_ms = match vendor_kind {
            VendorDrawerKind::Tenet => tenet_reset_at_ms(now_ms),
            VendorDrawerKind::Coda => coda_reset_at_ms(now_ms),
        };
        let bonus_map: HashMap<String, &VendorWeaponOffering> = snap
            .vendor_weapons
            .iter()
            .map(|w| (w.weapon_name.to_ascii_lowercase(), w))
            .collect();

        let mut strip = div().flex().flex_row().flex_wrap().gap(px(8.0));
        for (idx, weapon_name) in names.iter().enumerate() {
            let cat = resolve_catalog_by_name(catalog, catalog_by_lower, weapon_name);
            let card = if let Some(c) = cat {
                let p = c.internal_path.as_str();
                if catalog.local_icon_for(p).is_none() {
                    needed_icons.push(p.to_owned());
                }
                DrawerItemCard {
                    name: c.name_en.clone(),
                    internal_path: Some(c.internal_path.clone()),
                    category: c.category.clone(),
                    owned: owned_paths.contains(p),
                    subsumed: subsumed_paths.contains(p),
                }
            } else {
                DrawerItemCard {
                    name: (*weapon_name).to_owned(),
                    internal_path: None,
                    category: "Melee".to_owned(),
                    owned: false,
                    subsumed: false,
                }
            };
            let bonus = bonus_map.get(&weapon_name.to_ascii_lowercase()).copied();
            strip = strip.child(render_item_icon_card(
                format!("dailies-vendor-{}-{idx}", t.id),
                &card,
                bonus,
                catalog,
                theme,
                cx,
            ));
        }
        body = body.child(strip).child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.with_alpha(0.8))
                .child(format!(
                    "Rotates in {} · Element bonuses from Warframe Wiki",
                    format_dailies_countdown(rotates_ms, now_sec)
                )),
        );
    }

    // 4. 1999 Calendar upcoming days.
    if !t.calendar.is_empty() {
        has_content = true;
        let mut cal_list = div().flex().flex_col().gap(px(8.0));
        for day in &t.calendar {
            let mut day_box = div().flex().flex_col().gap(px(3.0)).child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(format!("DAY {}", day.day)),
            );
            let mut perks: Vec<&str> = Vec::new();
            for (ev_idx, ev) in day.events.iter().enumerate() {
                match ev.kind {
                    CalendarEventKind::Challenge => {
                        day_box = day_box.child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(ev.label.clone()),
                        );
                        if let Some(ref desc) = ev.description {
                            day_box = day_box.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.with_alpha(0.8))
                                    .child(desc.clone()),
                            );
                        }
                    }
                    CalendarEventKind::Reward => {
                        if let Some(ref path) = ev.internal_path
                            && catalog.local_icon_for(path.as_str()).is_none()
                        {
                            needed_icons.push(path.as_str().to_owned());
                        }
                        let chip_path = ev.internal_path.clone();
                        let cat_item = chip_path
                            .as_ref()
                            .and_then(|p| catalog.lookup_item(p.as_str()).cloned());
                        let mut chip = div()
                            .id(format!("dailies-cal-{}-{ev_idx}", day.day))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(theme.bg_deep().to_gpui_rgb())
                            .border_1()
                            .border_color(theme.hairline_border());
                        if let Some(ref p) = chip_path {
                            let category =
                                cat_item.as_ref().map_or("Misc", |c| c.category.as_str());
                            chip = chip
                                .cursor_pointer()
                                .hover(|s| s.border_color(theme.strong_border()))
                                .child(item_artwork(catalog, p.as_str(), category, 22.0, theme));
                            let target_path = p.clone();
                            chip = chip.on_click(cx.listener(move |this, _, _, cx| {
                                this.open_inspector(
                                    InspectorTarget::ItemDetail {
                                        internal_path: target_path.clone(),
                                        item: cat_item.clone(),
                                    },
                                    cx,
                                );
                            }));
                        }
                        chip = chip.child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.foreground.to_gpui_rgb())
                                .child(ev.label.clone()),
                        );
                        day_box = day_box.child(div().flex().flex_row().child(chip));
                    }
                    CalendarEventKind::Upgrade => {
                        perks.push(ev.label.as_str());
                    }
                }
            }
            if !perks.is_empty() {
                day_box = day_box.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("Perks: {}", perks.join(" · "))),
                );
            }
            cal_list = cal_list.child(day_box);
        }
        body = body.child(cal_list);
    }

    has_content.then(|| body.into_any_element())
}

fn render_item_icon_card(
    id: String,
    card: &DrawerItemCard,
    bonus: Option<&VendorWeaponOffering>,
    catalog: &CatalogState,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let art = if let Some(ref p) = card.internal_path {
        item_artwork(catalog, p.as_str(), &card.category, 46.0, theme)
    } else {
        item_artwork(catalog, "", &card.category, 46.0, theme)
    };

    let mut badges = div().flex().flex_row().items_center().gap(px(3.0));
    if card.owned {
        badges = badges.child(game_icon(
            catalog,
            "crafted",
            IconName::Check,
            11.0,
            theme.palette.success,
        ));
    }
    if card.subsumed {
        badges = badges.child(game_icon(
            catalog,
            "helminth",
            IconName::Sparkles,
            11.0,
            theme.palette.danger,
        ));
    }

    let mut box_el = div()
        .id(id)
        .w(px(82.0))
        .p(px(6.0))
        .rounded(px(7.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(if card.owned {
            theme.palette.success.with_alpha(0.45)
        } else {
            theme.hairline_border()
        })
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .justify_end()
                .h(px(12.0))
                .child(badges),
        )
        .child(art)
        .child(
            div()
                .text_xs()
                .text_color(theme.palette.foreground.to_gpui_rgb())
                .child(card.name.clone()),
        );

    if let Some(b) = bonus {
        let col = if b.bonus_pct >= 50 {
            theme.palette.success
        } else if b.bonus_pct >= 40 {
            theme.palette.accent
        } else {
            theme.palette.muted
        };
        box_el = box_el.child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(col.to_gpui_rgb())
                .child(format!("{} · {}%", b.element, b.bonus_pct)),
        );
    }

    if let Some(ref p) = card.internal_path {
        let path_owned = p.clone();
        let cat_item = catalog.lookup_item(p.as_str()).cloned();
        let relic_match = catalog
            .relics
            .iter()
            .find(|r| r.relic_path == path_owned)
            .cloned();
        box_el = box_el
            .cursor_pointer()
            .hover(|s| s.border_color(theme.strong_border()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(ref relic) = relic_match {
                    this.open_inspector(
                        InspectorTarget::RelicDetail {
                            relic: relic.clone(),
                        },
                        cx,
                    );
                } else {
                    this.open_inspector(
                        InspectorTarget::ItemDetail {
                            internal_path: path_owned.clone(),
                            item: cat_item.clone(),
                        },
                        cx,
                    );
                }
            }));
    }

    box_el.into_any_element()
}

fn square_action_btn(
    id: String,
    icon: IconName,
    color: HexColor,
    theme: &WarMonTheme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(21.0))
        .rounded(px(5.0))
        .bg(theme.palette.elevated.with_alpha(0.75))
        .border_1()
        .border_color(theme.hairline_border())
        .hover(|s| s.border_color(theme.strong_border()))
        .child(ui_icon(icon, 11.0, color))
}

fn task_matches_query(t: &TaskRowData, needle: &str, now_ms: u64) -> bool {
    if needle.is_empty() {
        return true;
    }
    if t.label.to_ascii_lowercase().contains(needle) {
        return true;
    }
    if t.detail
        .as_deref()
        .is_some_and(|d| d.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    if t.lines
        .iter()
        .any(|l| l.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    if t.item_cards
        .iter()
        .any(|c| c.name.to_ascii_lowercase().contains(needle))
    {
        return true;
    }
    if let Some(vk) = t.vendor {
        let weapons: &[&str] = match vk {
            VendorDrawerKind::Tenet => &TENET_MELEE_STOCK,
            VendorDrawerKind::Coda => coda_batch_weapons(now_ms),
        };
        if weapons
            .iter()
            .any(|w| w.to_ascii_lowercase().contains(needle))
        {
            return true;
        }
    }
    t.calendar.iter().any(|day| {
        day.events
            .iter()
            .any(|e| e.label.to_ascii_lowercase().contains(needle))
    })
}
