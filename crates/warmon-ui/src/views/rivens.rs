//! WFHelper-style `Rivens` view: authentic violet-obsidian Riven Mod cards with WFHelper grade
//! colors (`S..F`), white polarity icons, real decoded buffs/curses, Endo dissolve values,
//! interactive Unveiled / Veiled / Riven Finder tabs, and search filtering.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};
use gpui_kit::assets::IconName;
use serde_json::Value;
use warmon_app::{CatalogState, InventoryState};
use warmon_domain::{OwnedRiven, RivenGrade, compute_riven_endo_dissolve, grade_riven_intensity};

use crate::components::{
    InspectorTarget, empty_state, format_compact, format_int, game_icon, kpi_card_with_icon,
    page_header_with_icon, polarity_icon_key, section_panel, status_pill, table_row_shell, ui_icon,
    virtual_scroll_viewport,
};
use crate::shell::ShellRoot;
use crate::theme::WarMonTheme;
use crate::views::RivensViewState;

fn humanize_riven_tag(tag: &str) -> String {
    let tail = tag.rsplit('/').next().unwrap_or(tag);
    let cleaned = tail
        .strip_prefix("Weapon")
        .unwrap_or(tail)
        .strip_suffix("Mod")
        .unwrap_or(tail);
    match cleaned {
        "FireIterations" => "Multishot".to_owned(),
        "StunChance" => "Status Chance".to_owned(),
        "StunDuration" => "Status Duration".to_owned(),
        "CritChance" => "Critical Chance".to_owned(),
        "CritDamage" => "Critical Damage".to_owned(),
        "DamageAmount" => "Damage".to_owned(),
        "ElectricityDamage" => "Electricity".to_owned(),
        "FreezeDamage" => "Cold".to_owned(),
        "FireDamage" => "Heat".to_owned(),
        "ToxinDamage" => "Toxin".to_owned(),
        "ImpactDamage" => "Impact".to_owned(),
        "PunctureDamage" => "Puncture".to_owned(),
        "SlashDamage" => "Slash".to_owned(),
        "ZoomFov" => "Zoom".to_owned(),
        "FireRate" => "Fire Rate".to_owned(),
        "ReloadSpeed" => "Reload Speed".to_owned(),
        "AmmoMax" => "Ammo Maximum".to_owned(),
        "ClipMax" => "Magazine Capacity".to_owned(),
        "RecoilReduction" => "Weapon Recoil".to_owned(),
        "PunctureDepth" => "Punch Through".to_owned(),
        "ProjectileSpeed" => "Projectile Speed".to_owned(),
        "MeleeRange" => "Range".to_owned(),
        "MeleeComboEfficiency" => "Heavy Attack Efficiency".to_owned(),
        "MeleeComboInitialBonus" => "Initial Combo".to_owned(),
        "MeleeComboDuration" => "Combo Duration".to_owned(),
        "MeleeFinisherDamage" => "Finisher Damage".to_owned(),
        "FactionDamageGrineer" => "Damage to Grineer".to_owned(),
        "FactionDamageCorpus" => "Damage to Corpus".to_owned(),
        "FactionDamageInfested" => "Damage to Infested".to_owned(),
        other => warmon_app::state::humanize_internal_path(other),
    }
}

/// Normalize Warframe's 30-bit fixed-point Riven roll value (`0..2^30`) to `[0.0, 1.0]`.
fn normalize_riven_intensity(raw: f64) -> f64 {
    let abs = raw.abs();
    if abs > 1.0 {
        (abs / 1_073_741_824.0).clamp(0.0, 1.0)
    } else {
        abs.clamp(0.0, 1.0)
    }
}

fn parse_riven_stats(raw_json: Option<&str>) -> Vec<(String, f64)> {
    let Some(raw) = raw_json else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(arr) = val.as_array() {
        for entry in arr {
            if let Some(obj) = entry.as_object() {
                let tag = obj
                    .get("Tag")
                    .or_else(|| obj.get("tag"))
                    .or_else(|| obj.get("stat"))
                    .and_then(Value::as_str)
                    .unwrap_or("Stat");
                let v = obj
                    .get("Value")
                    .or_else(|| obj.get("value"))
                    .and_then(Value::as_f64)
                    .map_or(0.5, normalize_riven_intensity);
                out.push((humanize_riven_tag(tag), v));
            } else if let Some(s) = entry.as_str() {
                out.push((humanize_riven_tag(s), 0.5));
            }
        }
    } else if let Some(obj) = val.as_object() {
        let tag = obj
            .get("Tag")
            .or_else(|| obj.get("tag"))
            .and_then(Value::as_str)
            .unwrap_or("Curse");
        let v = obj
            .get("Value")
            .or_else(|| obj.get("value"))
            .and_then(Value::as_f64)
            .map_or(0.5, normalize_riven_intensity);
        out.push((humanize_riven_tag(tag), v));
    }
    out
}

fn riven_weapon_display(r: &OwnedRiven, catalog: &CatalogState) -> String {
    if let Some(ref compat) = r.compat_path {
        return catalog.display_name_for(compat.as_str());
    }
    if let Some(ref slug) = r.weapon_slug
        && !slug.is_empty()
    {
        return slug
            .split('_')
            .map(|w| {
                let mut ch = w.chars();
                match ch.next() {
                    Some(first) => format!("{}{}", first.to_uppercase(), ch.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    catalog.display_name_for(r.internal_path.as_str())
}

fn parse_challenge_label(raw: Option<&str>) -> String {
    let Some(s) = raw else {
        return "Unrevealed Challenge".to_owned();
    };
    if let Ok(v) = serde_json::from_str::<Value>(s)
        && let Some(t) = v.get("Type").and_then(Value::as_str)
    {
        return warmon_app::state::humanize_internal_path(t);
    }
    warmon_app::state::humanize_internal_path(s)
}

#[allow(clippy::too_many_arguments)]
pub fn render_rivens_view(
    inv: &Arc<InventoryState>,
    catalog: &Arc<CatalogState>,
    view_state: &RivensViewState,
    search_slot: AnyElement,
    content_width_px: f32,
    theme: &WarMonTheme,
    cx: &mut Context<ShellRoot>,
) -> AnyElement {
    let unveiled: Vec<_> = inv.rivens.iter().filter(|r| !r.is_veiled).collect();
    let veiled: Vec<_> = inv.rivens.iter().filter(|r| r.is_veiled).collect();
    let total_endo: i64 = unveiled
        .iter()
        .map(|r| compute_riven_endo_dissolve(r.mastery_req.unwrap_or(8), r.mod_rank, r.rerolls))
        .sum();
    let total_rolls: i64 = unveiled.iter().map(|r| i64::from(r.rerolls)).sum();

    let header = page_header_with_icon(
        game_icon(
            catalog,
            "nav_rivens",
            IconName::Gem,
            22.0,
            theme.semantic.presence_ingame,
        ),
        "Rivens",
        "Inspect rolled stats, WFHelper grade ratings, Endo dissolve value, and veiled challenges",
        Some(status_pill(
            format!("{} Total Rivens", inv.rivens.len()),
            theme.semantic.presence_ingame,
        )),
        theme,
    );

    let kpis = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "nav_rivens",
                IconName::Gem,
                18.0,
                theme.semantic.presence_ingame,
            ),
            "UNVEILED RIVENS",
            unveiled.len().to_string(),
            format!("{} total rolls invested", format_int(total_rolls)),
            theme.semantic.presence_ingame,
            theme,
        ))
        .child(kpi_card_with_icon(
            ui_icon(IconName::Lock, 15.0, theme.palette.accent),
            "VEILED RIVENS",
            veiled.len().to_string(),
            "Grouped by unlock challenge",
            theme.palette.accent,
            theme,
        ))
        .child(kpi_card_with_icon(
            game_icon(
                catalog,
                "endo",
                IconName::Zap,
                18.0,
                theme.semantic.currency_endo,
            ),
            "TOTAL ENDO DISSOLVE",
            format_compact(total_endo),
            format!("{} Endo exact", format_int(total_endo)),
            theme.semantic.currency_endo,
            theme,
        ));

    // Sub-tabs rail + search bar
    let tabs = [
        (0usize, format!("Unveiled ({})", unveiled.len())),
        (1usize, format!("Veiled ({})", veiled.len())),
        (2usize, "Riven Finder".to_owned()),
    ];
    let mut tab_pill_rail = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(4.0))
        .p(px(4.0))
        .rounded(px(9.0))
        .bg(theme.bg_deep().to_gpui_rgb())
        .border_1()
        .border_color(theme.hairline_border());
    for (idx, lbl) in tabs {
        let active = view_state.active_tab == idx;
        tab_pill_rail = tab_pill_rail.child(
            div()
                .id(format!("riven-tab-{idx}"))
                .cursor_pointer()
                .px(px(12.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(if active {
                    theme.semantic.presence_ingame.with_alpha(0.22)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .border_1()
                .border_color(if active {
                    theme.semantic.presence_ingame.with_alpha(0.55)
                } else {
                    theme.bg_deep().to_hsla()
                })
                .text_xs()
                .font_weight(if active {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    theme.semantic.presence_ingame.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view_states.rivens.active_tab = idx;
                    cx.notify();
                }))
                .child(lbl),
        );
    }

    let tab_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .child(tab_pill_rail)
        .child(div().flex_1().min_w(px(220.0)).child(search_slot));

    let q = view_state.search_query.trim().to_ascii_lowercase();

    let body: AnyElement = match view_state.active_tab {
        0 => {
            let matching: Vec<(usize, String)> = inv
                .rivens
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.is_veiled)
                .filter_map(|(r_idx, r)| {
                    let weapon = riven_weapon_display(r, catalog);
                    if !q.is_empty() && !weapon.to_ascii_lowercase().contains(&q) {
                        return None;
                    }
                    Some((r_idx, weapon))
                })
                .collect();

            if matching.is_empty() {
                section_panel(theme, IconName::Gem, "Unveiled Rivens", None)
                    .child(empty_state(
                        IconName::Gem,
                        "No Unveiled Rivens Found",
                        "Sync your inventory or clear the search query.",
                        theme,
                    ))
                    .into_any_element()
            } else {
                let cols = ((content_width_px / 300.0).floor() as u16)
                    .clamp(1, 5)
                    .min(matching.len().max(1) as u16);
                let cols_usize = usize::from(cols.max(1));
                let row_count = matching.len().div_ceil(cols_usize);
                let matching = Arc::new(matching);
                let inv = Arc::clone(inv);
                let catalog = Arc::clone(catalog);
                let sb_theme = theme.clone();
                let theme = theme.clone();
                let scroll_handle = view_state.scroll_handle.clone();

                let list = uniform_list(
                    "rivens-virtual-grid",
                    row_count,
                    cx.processor(move |_this, range: Range<usize>, _window, cx| {
                        let mut rendered_rows = Vec::with_capacity(range.len());

                        for row_idx in range {
                            let start = row_idx * cols_usize;
                            let end = (start + cols_usize).min(matching.len());
                            if start >= end {
                                continue;
                            }
                            let mut grid_row =
                                div().w_full().grid().grid_cols(cols).gap(px(12.0));

                            for (col_offset, (r_idx, weapon)) in
                                matching[start..end].iter().enumerate()
                            {
                                let Some(r) = inv.rivens.get(*r_idx) else {
                                    continue;
                                };
                                let idx = start + col_offset;
                                let endo = compute_riven_endo_dissolve(
                                    r.mastery_req.unwrap_or(8),
                                    r.mod_rank,
                                    r.rerolls,
                                );
                                let buffs = parse_riven_stats(r.buffs_json.as_deref());
                                let curses = parse_riven_stats(r.curse_json.as_deref());
                                let avg_intensity = if buffs.is_empty() {
                                    0.5
                                } else {
                                    buffs
                                        .iter()
                                        .map(|(_, v)| v.abs().clamp(0.0, 1.0))
                                        .sum::<f64>()
                                        / buffs.len() as f64
                                };
                                let grade = grade_riven_intensity(avg_intensity);
                                let grade_color = match grade {
                                    RivenGrade::S => theme.semantic.grade_s,
                                    RivenGrade::A => theme.semantic.grade_a,
                                    RivenGrade::B => theme.semantic.grade_b,
                                    RivenGrade::C => theme.semantic.grade_c,
                                    RivenGrade::D | RivenGrade::F => theme.semantic.grade_f,
                                };

                                let mut stats_col = div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .p(px(12.0))
                                    .flex_1()
                                    .overflow_hidden();
                                if buffs.is_empty() && curses.is_empty() {
                                    stats_col = stats_col.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.palette.muted.to_gpui_rgb())
                                            .child("Decoded stats pending fingerprint metadata"),
                                    );
                                } else {
                                    for (name, intensity) in &buffs {
                                        let sg = grade_riven_intensity(*intensity);
                                        let sg_col = match sg {
                                            RivenGrade::S => theme.semantic.grade_s,
                                            RivenGrade::A => theme.semantic.grade_a,
                                            RivenGrade::B => theme.semantic.grade_b,
                                            RivenGrade::C => theme.semantic.grade_c,
                                            RivenGrade::D | RivenGrade::F => theme.semantic.grade_f,
                                        };
                                        stats_col = stats_col.child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(
                                                            theme.palette.success.to_gpui_rgb(),
                                                        )
                                                        .child(format!("+ {name}")),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(sg_col.to_gpui_rgb())
                                                        .child(format!(
                                                            "{} ({:.0}%)",
                                                            sg.as_str(),
                                                            intensity * 100.0
                                                        )),
                                                ),
                                        );
                                    }
                                    for (name, intensity) in &curses {
                                        stats_col = stats_col.child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(
                                                            theme.palette.danger.to_gpui_rgb(),
                                                        )
                                                        .child(format!("- {name}")),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_xs()
                                                        .text_color(
                                                            theme.palette.muted.to_gpui_rgb(),
                                                        )
                                                        .child(format!("{:.0}%", intensity * 100.0)),
                                                ),
                                        );
                                    }
                                }

                                let oid = r.item_oid.clone();
                                let w_name = weapon.clone();
                                grid_row = grid_row.child(
                                    div()
                                        .id(format!("riven-card-{idx}"))
                                        .cursor_pointer()
                                        .flex()
                                        .flex_col()
                                        .justify_between()
                                        .w_full()
                                        .h(px(214.0))
                                        .min_w_0()
                                        .rounded(px(10.0))
                                        .bg(theme.palette.surface.to_gpui_rgb())
                                        .border_1()
                                        .border_color(theme.semantic.presence_ingame.with_alpha(0.30))
                                        .hover(|s| {
                                            s.bg(theme.palette.elevated.to_gpui_rgb()).border_color(
                                                theme.semantic.presence_ingame.with_alpha(0.75),
                                            )
                                        })
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h(px(2.0))
                                                .w_full()
                                                .bg(theme.semantic.presence_ingame.with_alpha(0.85)),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_inspector(
                                                InspectorTarget::RivenDetail {
                                                    item_oid: oid.clone(),
                                                    weapon_name: w_name.clone(),
                                                },
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .justify_between()
                                                .items_start()
                                                .gap(px(8.0))
                                                .p(px(11.0))
                                                .bg(theme.bg_deep().to_gpui_rgb())
                                                .border_b_1()
                                                .border_color(
                                                    theme.semantic.presence_ingame.with_alpha(0.22),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(3.0))
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_sm()
                                                                .font_weight(FontWeight::BOLD)
                                                                .text_color(
                                                                    theme
                                                                        .palette
                                                                        .foreground
                                                                        .to_gpui_rgb(),
                                                                )
                                                                .child(weapon.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .flex_row()
                                                                .items_center()
                                                                .gap(px(6.0))
                                                                .text_xs()
                                                                .text_color(
                                                                    theme
                                                                        .palette
                                                                        .muted
                                                                        .to_gpui_rgb(),
                                                                )
                                                                .child(format!(
                                                                    "MR {} · Rank {}/8",
                                                                    r.mastery_req.unwrap_or(8),
                                                                    r.mod_rank
                                                                ))
                                                                .child(
                                                                    if let Some(pol_key) = r
                                                                        .polarity
                                                                        .as_deref()
                                                                        .and_then(polarity_icon_key)
                                                                    {
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .size(px(18.0))
                                                                            .rounded(px(4.0))
                                                                            .bg(theme
                                                                                .palette
                                                                                .surface
                                                                                .to_gpui_rgb())
                                                                            .border_1()
                                                                            .border_color(
                                                                                theme
                                                                                    .hairline_border(
                                                                                    ),
                                                                            )
                                                                            .child(game_icon(
                                                                                &catalog,
                                                                                pol_key,
                                                                                IconName::Sparkles,
                                                                                12.0,
                                                                                theme
                                                                                    .palette
                                                                                    .foreground,
                                                                            ))
                                                                            .into_any_element()
                                                                    } else {
                                                                        div()
                                                                            .child(
                                                                                r.polarity
                                                                                    .as_deref()
                                                                                    .unwrap_or("—")
                                                                                    .trim_start_matches(
                                                                                        "AP_",
                                                                                    )
                                                                                    .to_owned(),
                                                                            )
                                                                            .into_any_element()
                                                                    },
                                                                ),
                                                        ),
                                                )
                                                .child(status_pill(
                                                    format!("Grade {}", grade.as_str()),
                                                    grade_color,
                                                )),
                                        )
                                        .child(stats_col)
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .justify_between()
                                                .items_center()
                                                .px(px(11.0))
                                                .py(px(7.0))
                                                .bg(theme.bg_deep().with_alpha(0.55))
                                                .border_t_1()
                                                .border_color(theme.hairline_border())
                                                .text_xs()
                                                .child(status_pill(
                                                    format!("{} Rolls", r.rerolls),
                                                    theme.palette.accent,
                                                ))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(
                                                            theme
                                                                .semantic
                                                                .currency_endo
                                                                .to_gpui_rgb(),
                                                        )
                                                        .child(game_icon(
                                                            &catalog,
                                                            "endo",
                                                            IconName::Zap,
                                                            13.0,
                                                            theme.semantic.currency_endo,
                                                        ))
                                                        .child(format_int(endo)),
                                                ),
                                        ),
                                );
                            }

                            rendered_rows.push(
                                div()
                                    .w_full()
                                    .pb(px(12.0))
                                    .child(grid_row)
                                    .into_any_element(),
                            );
                        }

                        rendered_rows
                    }),
                );
                virtual_scroll_viewport(list, &scroll_handle, &sb_theme, false).into_any_element()
            }
        }
        1 => {
            let mut challenge_groups: BTreeMap<String, usize> = BTreeMap::new();
            for r in &veiled {
                let label = parse_challenge_label(r.challenge_json.as_deref());
                if !q.is_empty() && !label.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                *challenge_groups.entry(label).or_insert(0) += 1;
            }
            let mut panel = section_panel(
                theme,
                IconName::Lock,
                format!("Veiled Rivens ({} grouped)", veiled.len()),
                None,
            );
            if challenge_groups.is_empty() {
                panel = panel.child(empty_state(
                    IconName::Lock,
                    "No Veiled Rivens",
                    "No veiled Rivens match your filter.",
                    theme,
                ));
            } else {
                for (idx, (challenge, count)) in challenge_groups.into_iter().enumerate() {
                    panel = panel.child(
                        table_row_shell(idx, theme)
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(challenge),
                            )
                            .child(status_pill(format!("×{count}"), theme.palette.accent)),
                    );
                }
            }
            div()
                .id("rivens-veiled-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(panel)
                .into_any_element()
        }
        _ => div()
            .id("rivens-finder-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                section_panel(
                    theme,
                    IconName::Search,
                    "WFM Riven Finder & Deep 6-Pass Scan",
                    Some(status_pill("12 req/min budget · Burst 3", theme.palette.accent)),
                )
                .child(
                    div()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_xs()
                                .child("Dedicated Riven auction search sub-bucket (`12 req/min`, burst `3`, 5-minute TTL cache) keeps normal WFM order browsing unaffected."),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.palette.muted.to_gpui_rgb())
                                .child("Connect your warframe.market account in Market to run Deep 6-Pass Riven Scans and compare live buyout prices."),
                        ),
                ),
            )
            .into_any_element(),
    };

    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(kpis)
        .child(tab_row)
        .child(body)
        .into_any_element()
}
