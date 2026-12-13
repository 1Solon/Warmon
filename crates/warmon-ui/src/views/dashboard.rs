//! 10-Widget `Dashboard` view (`M5.3`, `docs/spec/11-views-runs-dashboard-and-settings.md §2`):
//! Auto-hides unconfigured sources (`InventorySource::None` / WFM signed-out), supports workspace
//! widget ordering, monitor-clamped popout bounds, and honest Wayland always-on-top pin tooltips.

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_app::{ConfigState, InventoryState, MarketState, RunsState, WorldState};
use warmon_domain::{InventorySource, compute_pt_sum_of_best};

use crate::components::{format_countdown, pill_badge, section_card};
use crate::platform_window::detect_presentation_tier;
use crate::theme::WarMonTheme;

/// Canonical 10 Dashboard widget identifiers (`workspaces.toml`).
pub const ALL_DASHBOARD_WIDGETS: [&str; 10] = [
    "world_cycles",
    "active_fissures",
    "baro_kiteer",
    "arbitrations",
    "foundry_ready",
    "inventory_value",
    "market_orders",
    "recent_trades",
    "mastery_progress",
    "run_pbs",
];

/// Clamp a popout window's `[x, y, w, h]` bounds cleanly inside a monitor work area.
pub fn clamp_popout_bounds(bounds: [i32; 4], monitor: [i32; 4]) -> [i32; 4] {
    let [mx, my, mw, mh] = monitor;
    let w = bounds[2].clamp(320, mw.max(320));
    let h = bounds[3].clamp(220, mh.max(220));
    let x = bounds[0].clamp(mx, (mx + mw - w).max(mx));
    let y = bounds[1].clamp(my, (my + mh - h).max(my));
    [x, y, w, h]
}

/// Honest pin tooltip reflecting actual compositor support (never lies on Wayland!).
pub fn popout_pin_tooltip() -> &'static str {
    let tier = detect_presentation_tier();
    if tier.supports_always_on_top_pin() {
        "Pin popout always-on-top"
    } else {
        "Wayland compositors manage always-on-top via your window manager (pin unavailable)"
    }
}

pub fn render_dashboard_view(
    world: &WorldState,
    inv: &InventoryState,
    market: &MarketState,
    runs: &RunsState,
    cfg: &ConfigState,
    now_sec: u64,
    theme: &WarMonTheme,
) -> AnyElement {
    let has_inventory =
        cfg.config.inventory_source != InventorySource::None || !inv.holdings.is_empty();
    let has_wfm = market.authenticated || !market.my_orders.is_empty() || !market.trades.is_empty();

    let mut root = div().flex().flex_col().gap(px(12.0));
    root = root.child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(pill_badge(
                format!("Workspace: {}", cfg.workspaces.active().name),
                theme.palette.primary,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                popout_pin_tooltip(),
                theme.palette.muted,
                theme.palette.elevated,
            )),
    );

    let mut grid = div().flex().flex_row().flex_wrap().gap(px(10.0));
    let widget_list: Vec<&str> = if cfg.workspaces.active().dashboard_widgets.is_empty() {
        ALL_DASHBOARD_WIDGETS.to_vec()
    } else {
        cfg.workspaces
            .active()
            .dashboard_widgets
            .iter()
            .map(String::as_str)
            .collect()
    };

    for wid in widget_list {
        match wid {
            "world_cycles" => {
                let mut c = section_card(theme, "World Cycles");
                for cyc in &world.snapshot.cycles {
                    c = c.child(div().text_xs().child(format!(
                        "{}: {} ({})",
                        cyc.label,
                        cyc.state,
                        format_countdown(cyc.expiry_ms, now_sec)
                    )));
                }
                grid = grid.child(c);
            }
            "active_fissures" => {
                grid = grid.child(section_card(theme, "Active Fissures").child(
                    div().text_xs().child(format!(
                        "{} active Void Fissures tracked",
                        world.snapshot.fissures.len()
                    )),
                ));
            }
            "baro_kiteer" => {
                let baro_txt = world.snapshot.baro.as_ref().map_or_else(
                    || "Baro Ki'Teer schedule synced".to_owned(),
                    |b| {
                        if b.active {
                            format!("Active at {} ({} items)", b.location, b.inventory.len())
                        } else {
                            format!("Arriving at {}", b.location)
                        }
                    },
                );
                grid = grid.child(
                    section_card(theme, "Baro Ki'Teer").child(div().text_xs().child(baro_txt)),
                );
            }
            "arbitrations" => {
                grid = grid.child(section_card(theme, "Arbitrations").child(
                    div().text_xs().child(format!(
                        "{} upcoming nodes · {} favorite(s) · {} logged runs",
                        world.arbi_schedule.len(),
                        world.favorite_arbi_nodes.len(),
                        runs.arbi_runs.len()
                    )),
                ));
            }
            "foundry_ready" if has_inventory => {
                let ready = inv
                    .pending_recipes
                    .iter()
                    .filter(|p| p.completion_at_ms <= (now_sec as i64) * 1_000)
                    .count();
                grid = grid.child(section_card(theme, "Foundry Ready").child(
                    div().text_xs().child(format!(
                        "{ready} ready / {} crafting",
                        inv.pending_recipes.len()
                    )),
                ));
            }
            "inventory_value" if has_inventory => {
                grid = grid.child(section_card(theme, "Inventory Value").child(
                    div().text_xs().child(format!(
                        "{}p · {} holdings · {} Ducats",
                        inv.currencies.platinum,
                        inv.holdings.len(),
                        inv.currencies.ducats
                    )),
                ));
            }
            "market_orders" if has_wfm => {
                grid = grid.child(section_card(theme, "Market Orders").child(
                    div().text_xs().child(format!(
                        "{} active orders · {} riven contracts",
                        market.my_orders.len(),
                        market.my_riven_contracts.len()
                    )),
                ));
            }
            "recent_trades" if has_wfm => {
                grid = grid.child(
                    section_card(theme, "Recent Trades").child(
                        div()
                            .text_xs()
                            .child(format!("{} trades in ledger", market.trades.len())),
                    ),
                );
            }
            "mastery_progress" if has_inventory => {
                let mastered = inv.mastery_xp.iter().filter(|m| m.mastered).count();
                grid = grid.child(section_card(theme, "Mastery Progress").child(
                    div().text_xs().child(format!(
                        "{mastered} / {} items mastered",
                        inv.mastery_xp.len()
                    )),
                ));
            }
            "run_pbs" => {
                let sob = compute_pt_sum_of_best(&runs.pt_runs).map_or_else(
                    || "No PT PB yet".to_owned(),
                    |(ms, _)| format!("PT SoB {:.2}s", (ms as f64) / 1_000.0),
                );
                grid = grid.child(section_card(theme, "Run PBs").child(div().text_xs().child(
                    format!(
                        "{sob} · {} Mission · {} Arbi · {} PT runs",
                        runs.mission_runs.len(),
                        runs.arbi_runs.len(),
                        runs.pt_runs.len()
                    ),
                )));
            }
            _ => {}
        }
    }

    root = root.child(grid);
    root.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popout_bounds_clamp_inside_monitor_work_area() {
        assert_eq!(
            clamp_popout_bounds([2500, 1400, 600, 400], [0, 0, 1920, 1080]),
            [1320, 680, 600, 400]
        );
        assert_eq!(
            clamp_popout_bounds([-500, -100, 100, 100], [0, 0, 1920, 1080]),
            [0, 0, 320, 220]
        );
    }
}
