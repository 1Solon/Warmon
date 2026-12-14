//! Main WarMon GPUI shell: custom titlebar, collapsible workspace-ordered 15-view sidebar,
//! route history, Command Palette (`Ctrl+K`), Notification History bell, and unified Sheet host.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use warmon_app::{AppCommand, AppEvent, AppHandle, WikiSearchMode, WikiSearchResult};

use crate::components::{InspectorTarget, pill_badge, render_inspector_body};
use crate::i18n::{I18n, MsgKey};
use crate::router::{
    MarketTab, Route, RouteHistory, RunAnalysisTab, SettingsCategory, StatsTab, WorldTab,
};
use crate::store::UiStore;
use crate::theme::WarMonTheme;
use crate::views::{
    dashboard, foundry, inventory, market, market_analysis, mastery, missions, relics, rivens,
    run_analysis, settings, setup, stats, syndicates, wiki, world,
};

pub struct ShellRoot {
    app: Arc<AppHandle>,
    i18n: I18n,
    history: RouteHistory,
    sidebar_collapsed: bool,
    command_palette_open: bool,
    notifications_open: bool,
    setup_step: usize,
    wiki_result: WikiSearchResult,
    inspector: Option<InspectorTarget>,
    last_toast: Option<String>,
}

impl ShellRoot {
    pub fn new(app: Arc<AppHandle>, cx: &mut Context<Self>) -> Self {
        let store = cx.global::<UiStore>().clone();
        let initial_cfg = store.config.read(cx).snapshot().clone();
        let initial_route = Route::smart_landing(&initial_cfg.config);
        let i18n = I18n::new(initial_cfg.config.ui_locale.clone());

        // Observe relevant slices cleanly.
        cx.observe(&store.world, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.catalog, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.telemetry, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&store.config, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.alerts, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.inventory, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&store.market, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.runs, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.clock, |_, _, cx| cx.notify()).detach();

        // Register demand-driven 1s ClockSlice observation while World/Dashboard is active.
        store.clock.update(cx, crate::store::ClockSlice::subscribe);

        let events = app.events();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let should_focus = matches!(event, AppEvent::FocusMainWindow);
                let toast_msg = match &event {
                    AppEvent::Toast { title, body } => Some(format!("{title}: {body}")),
                    AppEvent::TriggerReceived(a) => Some(format!("Trigger: {}", a.as_cli_str())),
                    AppEvent::FocusMainWindow => None,
                };
                if let Some(msg) = toast_msg {
                    let _ = this.update(cx, |view, cx| {
                        view.last_toast = Some(msg);
                        cx.notify();
                    });
                }
                if should_focus {
                    cx.update(|cx| cx.activate(true));
                }
            }
        })
        .detach();

        Self {
            app,
            i18n,
            history: RouteHistory::new(initial_route),
            sidebar_collapsed: initial_cfg.workspaces.active().sidebar_collapsed,
            command_palette_open: false,
            notifications_open: false,
            setup_step: 0,
            wiki_result: WikiSearchResult::default(),
            inspector: None,
            last_toast: None,
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.push(route);
        self.command_palette_open = false;
        cx.notify();
    }

    fn render_inventory_source_bar(
        id_prefix: &str,
        cfg: &warmon_app::ConfigState,
        tel: &warmon_app::TelemetryState,
        theme: &WarMonTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use warmon_domain::InventorySource;
        let active_src = cfg.config.inventory_source;
        let sources = [
            (InventorySource::None, "None (Off)"),
            (InventorySource::LiveMemory, "Live Memory (Read-Only)"),
            (InventorySource::AlecaFrame, "AlecaFrame (lastData.dat)"),
            (InventorySource::InventoryFile, "Inventory File (JSON)"),
        ];
        let mut row = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (src, lbl) in sources {
            let is_active = src == active_src;
            row = row.child(
                div()
                    .id(format!("{id_prefix}-src-{src:?}"))
                    .cursor_pointer()
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(if is_active {
                        theme.palette.primary.to_gpui_rgb()
                    } else {
                        theme.palette.elevated.to_gpui_rgb()
                    })
                    .text_color(if is_active {
                        theme.palette.background.to_gpui_rgb()
                    } else {
                        theme.palette.foreground.to_gpui_rgb()
                    })
                    .text_xs()
                    .on_click(cx.listener(move |this, _, _, _| {
                        this.app.dispatch(AppCommand::SetInventorySource(src));
                    }))
                    .child(lbl),
            );
        }
        row = row.child(
            div()
                .id(format!("{id_prefix}-sync-now"))
                .cursor_pointer()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(theme.palette.accent.to_gpui_rgb())
                .text_color(theme.palette.background.to_gpui_rgb())
                .text_xs()
                .on_click(cx.listener(|this, _, _, _| {
                    this.app.dispatch(AppCommand::SyncInventoryNow);
                }))
                .child("Sync Inventory Now"),
        );

        let game_txt = if let Some(pid) = tel.telemetry_health.game_pid {
            format!("Warframe Running (PID {pid})")
        } else {
            "Warframe Not Detected".to_owned()
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(row)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .items_center()
                    .child(pill_badge(
                        game_txt,
                        if tel.telemetry_health.game_running {
                            theme.palette.success
                        } else {
                            theme.palette.muted
                        },
                        theme.palette.elevated,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(format!(
                                "Status: {}",
                                tel.telemetry_health.memory_read_status
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_titlebar(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let cfg = store.config.read(cx).snapshot().clone();
        let tel = store.telemetry.read(cx).snapshot().clone();
        let alerts = store.alerts.read(cx).snapshot().clone();
        let mkt = store.market.read(cx).snapshot().clone();
        let presence_pill = mkt
            .presence
            .as_ref()
            .map_or_else(|| "WFM: Off".to_owned(), |p| format!("WFM: {:?}", p.status));

        let title = if cfg.safe_mode {
            self.i18n.t(MsgKey::AppSafeMode)
        } else {
            self.i18n.t(MsgKey::AppName)
        };
        let health_label = if tel.network_health.offline {
            self.i18n.t(MsgKey::StatusOffline)
        } else {
            self.i18n.t(MsgKey::StatusOnline)
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(40.0))
            .px(px(12.0))
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_b_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme.palette.primary.to_gpui_rgb())
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .id("btn-back")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.palette.elevated.to_gpui_rgb())
                            .text_xs()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.history.back().is_some() {
                                    cx.notify();
                                }
                            }))
                            .child("←"),
                    )
                    .child(
                        div()
                            .id("btn-fwd")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(theme.palette.elevated.to_gpui_rgb())
                            .text_xs()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.history.forward().is_some() {
                                    cx.notify();
                                }
                            }))
                            .child("→"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("btn-palette")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command_palette_open = !this.command_palette_open;
                                cx.notify();
                            }))
                            .child(pill_badge(
                                self.i18n.t(MsgKey::CommandPaletteHint),
                                theme.palette.muted,
                                theme.palette.elevated,
                            )),
                    )
                    .child(
                        div()
                            .id("btn-wfm-presence")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate(
                                    Route::Market {
                                        tab: MarketTab::Sell,
                                    },
                                    cx,
                                );
                            }))
                            .child(pill_badge(
                                presence_pill,
                                if mkt.authenticated {
                                    theme.palette.success
                                } else {
                                    theme.palette.muted
                                },
                                theme.palette.elevated,
                            )),
                    )
                    .child(
                        div()
                            .id("btn-health")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate(
                                    Route::Settings {
                                        category: SettingsCategory::About,
                                    },
                                    cx,
                                );
                            }))
                            .child(pill_badge(
                                health_label,
                                if tel.network_health.offline {
                                    theme.palette.warning
                                } else {
                                    theme.palette.success
                                },
                                theme.palette.elevated,
                            )),
                    )
                    .child(
                        div()
                            .id("btn-bell")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notifications_open = !this.notifications_open;
                                cx.notify();
                            }))
                            .child(pill_badge(
                                format!("Bell ({})", alerts.unread_count),
                                theme.palette.accent,
                                theme.palette.elevated,
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let cfg = store.config.read(cx).snapshot().clone();
        let active_id = self.history.current().sidebar_id();

        let mut rail = div()
            .flex()
            .flex_col()
            .justify_between()
            .w(px(if self.sidebar_collapsed { 56.0 } else { 196.0 }))
            .h_full()
            .p(px(8.0))
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_r_1()
            .border_color(theme.palette.border.to_gpui_rgb());

        let mut top_nav = div().flex().flex_col().gap(px(4.0));
        for id in &cfg.workspaces.active().sidebar_order {
            if id == "settings" || cfg.workspaces.active().hidden_routes.contains(id) {
                continue;
            }
            let Some(route) = Route::from_sidebar_id(id) else {
                continue;
            };
            let is_active = active_id == Some(id.as_str());
            let label = sidebar_label(&self.i18n, id);
            let display = if self.sidebar_collapsed {
                label.chars().take(2).collect::<String>()
            } else {
                label.to_owned()
            };
            let nav_id = format!("nav-{id}");
            top_nav = top_nav.child(
                div()
                    .id(nav_id)
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(if is_active {
                        theme.palette.elevated.to_gpui_rgb()
                    } else {
                        theme.palette.surface.to_gpui_rgb()
                    })
                    .text_xs()
                    .text_color(if is_active {
                        theme.palette.primary.to_gpui_rgb()
                    } else {
                        theme.palette.foreground.to_gpui_rgb()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(route.clone(), cx);
                    }))
                    .child(display),
            );
        }

        let footer = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .id("nav-settings")
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(if active_id == Some("settings") {
                        theme.palette.elevated.to_gpui_rgb()
                    } else {
                        theme.palette.surface.to_gpui_rgb()
                    })
                    .text_xs()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.navigate(
                            Route::Settings {
                                category: SettingsCategory::General,
                            },
                            cx,
                        );
                    }))
                    .child(if self.sidebar_collapsed {
                        "St".to_owned()
                    } else {
                        self.i18n.t(MsgKey::NavSettings).to_owned()
                    }),
            )
            .child(
                div()
                    .id("nav-collapse")
                    .cursor_pointer()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_xs()
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_collapsed = !this.sidebar_collapsed;
                        cx.notify();
                    }))
                    .child(if self.sidebar_collapsed {
                        "»"
                    } else {
                        "« Collapse"
                    }),
            );

        rail = rail.child(top_nav).child(footer);
        rail.into_any_element()
    }

    fn render_active_view(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let world_state = store.world.read(cx).snapshot().clone();
        let catalog_state = store.catalog.read(cx).snapshot().clone();
        let cfg_state = store.config.read(cx).snapshot().clone();
        let tel_state = store.telemetry.read(cx).snapshot().clone();
        let alerts_state = store.alerts.read(cx).snapshot().clone();
        let inv_state = store.inventory.read(cx).snapshot().clone();
        let mkt_state = store.market.read(cx).snapshot().clone();
        let runs_state = store.runs.read(cx).snapshot().clone();
        let now_sec = store.clock.read(cx).now_epoch_sec();

        match self.history.current().clone() {
            Route::Setup => {
                let finish_cfg = cfg_state.config.clone();
                let mut setup_col =
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(setup::render_setup_view(
                            self.setup_step,
                            &cfg_state,
                            &tel_state,
                            theme,
                            &self.i18n,
                        ));
                if self.setup_step == 1 {
                    setup_col = setup_col.child(div().px(px(24.0)).child(
                        Self::render_inventory_source_bar(
                            "setup", &cfg_state, &tel_state, theme, cx,
                        ),
                    ));
                }
                setup_col
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .px(px(24.0))
                            .child(
                                div()
                                    .id("setup-prev")
                                    .cursor_pointer()
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(theme.palette.elevated.to_gpui_rgb())
                                    .text_xs()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.setup_step = this.setup_step.saturating_sub(1);
                                        cx.notify();
                                    }))
                                    .child(self.i18n.t(MsgKey::ActionBack).to_owned()),
                            )
                            .child(
                                div()
                                    .id("setup-next")
                                    .cursor_pointer()
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(theme.palette.primary.to_gpui_rgb())
                                    .text_color(theme.palette.background.to_gpui_rgb())
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.setup_step < 3 {
                                            this.setup_step += 1;
                                            cx.notify();
                                        } else {
                                            let mut updated = finish_cfg.clone();
                                            updated.setup_completed = true;
                                            let dest = Route::smart_landing(&updated);
                                            this.app.dispatch(AppCommand::UpdateConfig(Box::new(
                                                updated,
                                            )));
                                            this.navigate(dest, cx);
                                        }
                                    }))
                                    .child(if self.setup_step < 3 {
                                        self.i18n.t(MsgKey::ActionNext).to_owned()
                                    } else {
                                        self.i18n.t(MsgKey::ActionFinish).to_owned()
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            Route::World { tab } => {
                let tabs = [
                    (WorldTab::World, self.i18n.t(MsgKey::WorldTabWorld)),
                    (WorldTab::Arbis, self.i18n.t(MsgKey::WorldTabArbis)),
                    (WorldTab::Dailies, self.i18n.t(MsgKey::WorldTabDailies)),
                    (WorldTab::Baro, self.i18n.t(MsgKey::WorldTabBaro)),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0)).items_center();
                for (t, lbl) in tabs {
                    let active = t == tab;
                    bar = bar.child(
                        div()
                            .id(format!("world-tab-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::World { tab: t }, cx);
                            }))
                            .child(lbl.to_owned()),
                    );
                }
                bar = bar.child(
                    div()
                        .id("world-refresh")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .text_xs()
                        .on_click(cx.listener(|this, _, _, _| {
                            this.app.dispatch(AppCommand::RefreshWorldState);
                        }))
                        .child(self.i18n.t(MsgKey::ActionRefresh).to_owned()),
                );

                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar)
                    .child(world::render_world_view(
                        tab,
                        &world_state,
                        now_sec,
                        theme,
                        &self.i18n,
                    ))
                    .into_any_element()
            }
            Route::Wiki { mode } => {
                let modes = [
                    (WikiSearchMode::Item, self.i18n.t(MsgKey::WikiModeItem)),
                    (WikiSearchMode::Place, self.i18n.t(MsgKey::WikiModePlace)),
                    (WikiSearchMode::Enemy, self.i18n.t(MsgKey::WikiModeEnemy)),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0));
                for (m, lbl) in modes {
                    let active = m == mode;
                    bar = bar.child(
                        div()
                            .id(format!("wiki-mode-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Wiki { mode: m }, cx);
                            }))
                            .child(lbl.to_owned()),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar)
                    .child(wiki::render_wiki_view(
                        mode,
                        &catalog_state,
                        &self.wiki_result,
                        theme,
                        &self.i18n,
                    ))
                    .into_any_element()
            }
            Route::Settings { category } => {
                let cats = [
                    (
                        SettingsCategory::General,
                        self.i18n.t(MsgKey::SettingsCatGeneral),
                    ),
                    (
                        SettingsCategory::Notifications,
                        self.i18n.t(MsgKey::SettingsCatNotifications),
                    ),
                    (
                        SettingsCategory::Inventory,
                        self.i18n.t(MsgKey::SettingsCatInventory),
                    ),
                    (
                        SettingsCategory::Overlay,
                        self.i18n.t(MsgKey::SettingsCatOverlay),
                    ),
                    (
                        SettingsCategory::Appearance,
                        self.i18n.t(MsgKey::SettingsCatAppearance),
                    ),
                    (
                        SettingsCategory::About,
                        self.i18n.t(MsgKey::SettingsCatAbout),
                    ),
                ];
                let mut bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
                for (c, lbl) in cats {
                    let active = c == category;
                    bar = bar.child(
                        div()
                            .id(format!("settings-cat-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Settings { category: c }, cx);
                            }))
                            .child(lbl.to_owned()),
                    );
                }
                let mut col = div().flex().flex_col().gap(px(12.0)).child(bar).child(
                    settings::render_settings_view(
                        category,
                        &cfg_state,
                        &tel_state,
                        &alerts_state,
                        theme,
                        &self.i18n,
                    ),
                );
                if category == SettingsCategory::Inventory {
                    col = col.child(Self::render_inventory_source_bar(
                        "settings-inv",
                        &cfg_state,
                        &tel_state,
                        theme,
                        cx,
                    ));
                }
                col.into_any_element()
            }
            Route::Dashboard => dashboard::render_dashboard_view(
                &world_state,
                &inv_state,
                &mkt_state,
                &runs_state,
                &cfg_state,
                now_sec,
                theme,
            ),
            Route::Inventory => div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(Self::render_inventory_source_bar(
                    "inv-view", &cfg_state, &tel_state, theme, cx,
                ))
                .child(inventory::render_inventory_view(
                    &inv_state,
                    &catalog_state,
                    theme,
                    &self.i18n,
                ))
                .into_any_element(),
            Route::Foundry => foundry::render_foundry_view(
                &inv_state,
                &catalog_state,
                &cfg_state,
                now_sec,
                theme,
                &self.i18n,
            ),
            Route::Mastery => {
                mastery::render_mastery_view(&inv_state, &catalog_state, theme, &self.i18n)
            }
            Route::Syndicates => syndicates::render_syndicates_view(&inv_state, theme),
            Route::Missions => {
                missions::render_missions_view(&runs_state, &cfg_state, theme, &self.i18n)
            }
            Route::Relics => relics::render_relics_view(
                &inv_state,
                &catalog_state,
                warmon_domain::RelicQuality::Radiant,
                4,
                theme,
            ),
            Route::Rivens => rivens::render_rivens_view(&inv_state, theme),
            Route::Market { tab } => {
                let tabs = [
                    (MarketTab::Browse, "Browse"),
                    (MarketTab::Sell, "Sell"),
                    (MarketTab::Buy, "Buy"),
                    (MarketTab::MyRivens, "My Rivens"),
                    (MarketTab::Alerts, "Alerts"),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0));
                for (t, lbl) in tabs {
                    let active = t == tab;
                    bar = bar.child(
                        div()
                            .id(format!("market-tab-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Market { tab: t }, cx);
                            }))
                            .child(lbl),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar)
                    .child(market::render_market_view(
                        tab,
                        &mkt_state,
                        &inv_state,
                        &catalog_state,
                        &alerts_state,
                        theme,
                    ))
                    .into_any_element()
            }
            Route::MarketAnalysis => {
                market_analysis::render_market_analysis_view(&mkt_state, &inv_state, theme)
            }
            Route::Stats { tab } => {
                let tabs = [
                    (StatsTab::Tracking, "Tracking"),
                    (StatsTab::Personal, "Personal"),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0));
                for (t, lbl) in tabs {
                    let active = t == tab;
                    bar = bar.child(
                        div()
                            .id(format!("stats-tab-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Stats { tab: t }, cx);
                            }))
                            .child(lbl),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar)
                    .child(stats::render_stats_view(
                        tab,
                        &inv_state,
                        &mkt_state,
                        &runs_state,
                        theme,
                    ))
                    .into_any_element()
            }
            Route::RunAnalysis { tab, .. } => {
                let tabs = [
                    (RunAnalysisTab::Arbitrations, "Arbitrations"),
                    (RunAnalysisTab::ProfitTaker, "Profit-Taker"),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0));
                for (t, lbl) in tabs {
                    let active = t == tab;
                    bar = bar.child(
                        div()
                            .id(format!("run-tab-{lbl}"))
                            .cursor_pointer()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                theme.palette.primary.to_gpui_rgb()
                            } else {
                                theme.palette.elevated.to_gpui_rgb()
                            })
                            .text_color(if active {
                                theme.palette.background.to_gpui_rgb()
                            } else {
                                theme.palette.foreground.to_gpui_rgb()
                            })
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(
                                    Route::RunAnalysis {
                                        tab: t,
                                        run_id: None,
                                        node_filter: None,
                                    },
                                    cx,
                                );
                            }))
                            .child(lbl),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(bar)
                    .child(run_analysis::render_run_analysis_view(
                        tab,
                        &runs_state,
                        theme,
                    ))
                    .into_any_element()
            }
        }
    }
}

impl Render for ShellRoot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<WarMonTheme>().clone();
        let is_setup = matches!(self.history.current(), Route::Setup);

        let mut body = div().flex().flex_row().flex_1().size_full();
        if !is_setup {
            body = body.child(self.render_sidebar(&theme, cx));
        }

        let content = div()
            .flex_1()
            .p(px(16.0))
            .overflow_hidden()
            .child(self.render_active_view(&theme, cx));
        body = body.child(content);

        if self.notifications_open {
            let alerts = cx.global::<UiStore>().alerts.read(cx).snapshot().clone();
            let mut panel = div()
                .w(px(340.0))
                .h_full()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_l_1()
                .border_color(theme.palette.border.to_gpui_rgb())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::BOLD)
                                .child("Notification History (500-Entry Log)"),
                        )
                        .child(
                            div()
                                .id("btn-quick-snooze")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.app
                                        .dispatch(AppCommand::SetQuickSnoozeMinutes(Some(30)));
                                }))
                                .child(pill_badge(
                                    "Snooze 30m",
                                    theme.palette.warning,
                                    theme.palette.elevated,
                                )),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("Gate: {}", alerts.health.active_gate_state)),
                );
            for item in alerts.notification_log.iter().take(15) {
                panel = panel.child(
                    div()
                        .text_xs()
                        .child(format!("[{}] {}", item.source, item.title)),
                );
            }
            body = body.child(panel);
        } else if let Some(ref target) = self.inspector {
            body = body.child(
                div()
                    .w(px(360.0))
                    .h_full()
                    .p(px(14.0))
                    .bg(theme.palette.surface.to_gpui_rgb())
                    .border_l_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .child(render_inspector_body(target, &theme)),
            );
        }

        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.palette.background.to_gpui_rgb())
            .text_color(theme.palette.foreground.to_gpui_rgb())
            .child(self.render_titlebar(&theme, cx))
            .child(body);
        if let Some(ref toast) = self.last_toast {
            root = root.child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .border_t_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .text_xs()
                    .text_color(theme.palette.primary.to_gpui_rgb())
                    .child(toast.clone()),
            );
        }
        root
    }
}

fn sidebar_label<'a>(i18n: &'a I18n, id: &str) -> &'a str {
    match id {
        "dashboard" => i18n.t(MsgKey::NavDashboard),
        "inventory" => i18n.t(MsgKey::NavInventory),
        "foundry" => i18n.t(MsgKey::NavFoundry),
        "mastery" => i18n.t(MsgKey::NavMastery),
        "relics" => i18n.t(MsgKey::NavRelics),
        "rivens" => i18n.t(MsgKey::NavRivens),
        "market" => i18n.t(MsgKey::NavMarket),
        "market_analysis" => i18n.t(MsgKey::NavMarketAnalysis),
        "world" => i18n.t(MsgKey::NavWorld),
        "syndicates" => i18n.t(MsgKey::NavSyndicates),
        "missions" => i18n.t(MsgKey::NavMissions),
        "run_analysis" => i18n.t(MsgKey::NavRunAnalysis),
        "stats" => i18n.t(MsgKey::NavStats),
        "wiki" => i18n.t(MsgKey::NavWiki),
        "settings" => i18n.t(MsgKey::NavSettings),
        _ => "View",
    }
}
