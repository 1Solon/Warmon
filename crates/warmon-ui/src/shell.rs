//! Main WarMon GPUI shell: sleek titlebar with live currency mini-strip, grouped icon sidebar,
//! native scrolling, live `gpui-kit` search inputs, Command Palette modal, Notification drawer,
//! and right-hand slide-over Item/Relic/Riven Inspector Sheet.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext, Context, CursorStyle, DragMoveEvent, Entity, FontWeight,
    ImgResourceLoader, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    Render, Resource, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use warmon_app::{AppCommand, AppEvent, AppHandle, WikiSearchMode, WikiSearchResult};
use warmon_domain::{
    AppConfig, DEFAULT_SIDEBAR_ORDER, InventorySource, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH_DEFAULT,
    SidebarDrag, WorkspacesConfig, sidebar_drag_outcome,
};

use crate::components::{
    InspectorTarget, format_compact, format_int, game_icon, page_header, page_header_with_icon,
    render_inspector_body, status_pill, ui_icon,
};
use crate::i18n::{I18n, MsgKey};
use crate::router::{
    MarketTab, Route, RouteHistory, RunAnalysisTab, SettingsCategory, StatsTab, WorldTab,
};
use crate::store::UiStore;
use crate::theme::WarMonTheme;
use crate::views::{
    ViewStates, dashboard, foundry, inventory, market, market_analysis, mastery, missions, relics,
    rivens, run_analysis, settings, setup, stats, syndicates, wiki, world,
};

const TOAST_AUTO_DISMISS: Duration = Duration::from_secs(5);

pub struct ShellRoot {
    app: Arc<AppHandle>,
    i18n: I18n,
    history: RouteHistory,
    sidebar_collapsed: bool,
    /// Last expanded **Sidebar** width in px; kept while collapsed to the **Rail**.
    sidebar_width: u16,
    /// Live pointer x (px) while the **Sidebar** resize grip is being dragged.
    sidebar_drag_x: Option<f32>,
    command_palette_open: bool,
    notifications_open: bool,
    setup_step: usize,
    wiki_result: WikiSearchResult,
    inspector: Option<InspectorTarget>,
    last_toast: Option<String>,
    toast_seq: u64,
    clock_subscribed: bool,
    pub view_states: ViewStates,
    requested_icons: HashSet<String>,
    last_catalog_count: usize,
    inv_search: Entity<InputState>,
    foundry_search: Entity<InputState>,
    mastery_search: Entity<InputState>,
    relics_search: Entity<InputState>,
    rivens_search: Entity<InputState>,
    market_search: Entity<InputState>,
    wiki_search: Entity<InputState>,
    dailies_search: Entity<InputState>,
    dailies_custom_input: Entity<InputState>,
    palette_search: Entity<InputState>,
    palette_query: String,
    _subscriptions: Vec<Subscription>,
}

impl ShellRoot {
    pub fn new(
        app: Arc<AppHandle>,
        initial_route_override: Option<Route>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = cx.global::<UiStore>().clone();
        let initial_cfg = store.config.read(cx).snapshot().clone();
        let initial_route =
            initial_route_override.unwrap_or_else(|| Route::smart_landing(&initial_cfg.config));
        let i18n = I18n::new(initial_cfg.config.ui_locale.clone());
        predecode_sidebar_icons(cx);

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
        cx.observe(&store.clock, |this, _, cx| {
            if this.clock_subscribed {
                cx.notify();
            }
        })
        .detach();

        let initial_clock = route_needs_live_clock(&initial_route);
        if initial_clock {
            store.clock.update(cx, crate::store::ClockSlice::subscribe);
        }

        let inv_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search items, parts, mods, relics…")
        });
        let foundry_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let mastery_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search warframes, weapons, companions…")
        });
        let relics_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search relics (e.g. Axi, Meso)…"));
        let rivens_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter rivens by weapon or challenge…")
        });
        let market_search = cx
            .new(|cx| InputState::new(window, cx).placeholder("Search tradable items in catalog…"));
        let wiki_search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Type 2+ characters to search offline FTS5 catalog & drop tables…")
        });
        let dailies_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search tasks…"));
        let dailies_custom_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add custom task…"));
        let palette_search = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Jump to any view or search catalog items…")
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(&inv_search, window, {
            let input = inv_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.inventory.search_query = input.read(cx).value().to_string();
                    this.view_states.inventory.visible_limit = 48;
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&foundry_search, window, {
            let input = foundry_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.foundry.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&mastery_search, window, {
            let input = mastery_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.mastery.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&relics_search, window, {
            let input = relics_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.relics.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&rivens_search, window, {
            let input = rivens_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.rivens.search_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&market_search, window, {
            let input = market_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.market_search = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&wiki_search, window, {
            let input = wiki_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    let q = input.read(cx).value().to_string();
                    this.trigger_wiki_search(q, cx);
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&dailies_search, window, {
            let input = dailies_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.world.dailies_search_query =
                        input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&dailies_custom_input, window, {
            let input = dailies_custom_input.clone();
            move |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.view_states.world.dailies_draft_label = input.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.submit_custom_daily(window, cx);
                }
                _ => {}
            }
        }));
        subscriptions.push(cx.subscribe_in(&palette_search, window, {
            let input = palette_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.palette_query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }
        }));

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
                        view.show_toast(msg, cx);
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
            sidebar_width: initial_cfg.workspaces.active().expanded_sidebar_width(),
            sidebar_drag_x: None,
            command_palette_open: false,
            notifications_open: false,
            setup_step: 0,
            wiki_result: WikiSearchResult::default(),
            inspector: None,
            last_toast: None,
            toast_seq: 0,
            clock_subscribed: initial_clock,
            view_states: ViewStates::default(),
            requested_icons: HashSet::new(),
            last_catalog_count: 0,
            inv_search,
            foundry_search,
            mastery_search,
            relics_search,
            rivens_search,
            market_search,
            wiki_search,
            dailies_search,
            dailies_custom_input,
            palette_search,
            palette_query: String::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn dispatch(&self, cmd: AppCommand) {
        self.app.dispatch(cmd);
    }

    pub fn submit_custom_daily(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.view_states.world.dailies_draft_label.trim().to_owned();
        if label.is_empty() {
            return;
        }
        let period = self.view_states.world.dailies_draft_period;
        self.app
            .dispatch(AppCommand::AddCustomDaily { label, period });
        self.view_states.world.dailies_draft_label.clear();
        self.dailies_custom_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        self.last_toast = Some(msg);
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_AUTO_DISMISS).await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_seq == seq {
                    view.last_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.push(route);
        self.command_palette_open = false;
        self.sync_clock_subscription(cx);
        cx.notify();
    }

    fn sync_clock_subscription(&mut self, cx: &mut Context<Self>) {
        let needed = route_needs_live_clock(self.history.current());
        if needed == self.clock_subscribed {
            return;
        }
        let clock = cx.global::<UiStore>().clock.clone();
        if needed {
            clock.update(cx, crate::store::ClockSlice::subscribe);
        } else {
            clock.update(cx, |c, _| c.unsubscribe());
        }
        self.clock_subscribed = needed;
    }

    pub fn open_inspector(&mut self, target: InspectorTarget, cx: &mut Context<Self>) {
        self.notifications_open = false;
        self.inspector = Some(target);
        cx.notify();
    }

    pub fn set_theme_preset(&mut self, preset_id: &str, cx: &mut Context<Self>) {
        let next_theme = WarMonTheme::preset(preset_id);
        next_theme.sync_gpui_kit(cx);
        cx.set_global(next_theme);
        self.update_config_field(|c| preset_id.clone_into(&mut c.theme_preset), cx);
        cx.refresh_windows();
    }

    pub fn update_config_field(
        &mut self,
        mutate: impl FnOnce(&mut AppConfig),
        cx: &mut Context<Self>,
    ) {
        let store = cx.global::<UiStore>();
        let mut cfg = store.config.read(cx).snapshot().config.clone();
        mutate(&mut cfg);
        self.app.dispatch(AppCommand::UpdateConfig(Box::new(cfg)));
        cx.notify();
    }

    fn update_active_workspace(
        &mut self,
        mutate: impl FnOnce(&mut warmon_domain::WorkspaceLayout),
        cx: &mut Context<Self>,
    ) {
        let config = cx.global::<UiStore>().config.clone();
        let mut next = (**config.read(cx).snapshot()).clone();
        mutate(next.workspaces.active_mut());
        let workspaces: WorkspacesConfig = next.workspaces.clone();
        // Publish locally first so a second change before the app echoes back builds on this one.
        config.update(cx, |slice, cx| slice.set(Arc::new(next), cx));
        self.app
            .dispatch(AppCommand::UpdateWorkspaces(Box::new(workspaces)));
        cx.notify();
    }

    fn set_sidebar_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.sidebar_collapsed = collapsed;
        self.update_active_workspace(|w| w.sidebar_collapsed = collapsed, cx);
    }

    /// Commit the dragged width: snap to the **Rail** or save the new expanded width.
    fn finish_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(x) = self.sidebar_drag_x.take() else {
            return;
        };
        match sidebar_drag_outcome(x) {
            SidebarDrag::Rail => self.set_sidebar_collapsed(true, cx),
            SidebarDrag::Expanded(width) => self.set_sidebar_expanded(width, cx),
        }
    }

    fn set_sidebar_expanded(&mut self, width: u16, cx: &mut Context<Self>) {
        self.sidebar_collapsed = false;
        self.sidebar_width = width;
        self.update_active_workspace(
            |w| {
                w.sidebar_collapsed = false;
                w.sidebar_width = width;
            },
            cx,
        );
    }

    /// Rendered **Sidebar** width and whether it is showing as the **Rail**, following a live drag.
    fn sidebar_layout(&self) -> (f32, bool) {
        let outcome = match self.sidebar_drag_x {
            Some(x) => sidebar_drag_outcome(x),
            None if self.sidebar_collapsed => SidebarDrag::Rail,
            None => SidebarDrag::Expanded(self.sidebar_width),
        };
        match outcome {
            SidebarDrag::Rail => (f32::from(SIDEBAR_RAIL_WIDTH), true),
            SidebarDrag::Expanded(width) => (f32::from(width), false),
        }
    }

    fn trigger_wiki_search(&mut self, query: String, cx: &mut Context<Self>) {
        let mode = match self.history.current() {
            Route::Wiki { mode } => *mode,
            _ => WikiSearchMode::Item,
        };
        if query.trim().len() < 2 {
            self.wiki_result = WikiSearchResult {
                query,
                ..Default::default()
            };
            cx.notify();
            return;
        }
        let app = Arc::clone(&self.app);
        cx.spawn(async move |this, cx| {
            let rx = app.search_wiki_async(mode, query, None, false);
            if let Ok(res) = rx.recv().await {
                let _ = this.update(cx, |view, cx| {
                    view.wiki_result = res;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn enqueue_missing_icons(&mut self, keys: Vec<String>) {
        let mut batch = Vec::new();
        for key in keys {
            if self.requested_icons.insert(key.clone()) {
                batch.push(key);
                if batch.len() >= 120 {
                    break;
                }
            }
        }
        if !batch.is_empty() {
            self.app.dispatch(AppCommand::EnsureIcons(batch));
        }
    }

    fn render_search_box(input: &Entity<InputState>, theme: &WarMonTheme) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(2.0))
            .rounded(px(8.0))
            .bg(theme.palette.elevated.to_gpui_rgb())
            .border_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(ui_icon(IconName::Search, 14.0, theme.palette.muted))
            .child(div().flex_1().child(Input::new(input).appearance(false)))
            .into_any_element()
    }

    fn render_inventory_source_bar(
        id_prefix: &str,
        cfg: &warmon_app::ConfigState,
        tel: &warmon_app::TelemetryState,
        theme: &WarMonTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    .rounded(px(7.0))
                    .bg(if is_active {
                        theme.palette.primary.with_alpha(0.18)
                    } else {
                        theme.palette.elevated.to_hsla()
                    })
                    .border_1()
                    .border_color(if is_active {
                        theme.palette.primary.with_alpha(0.50)
                    } else {
                        theme.palette.border.to_hsla()
                    })
                    .text_color(if is_active {
                        theme.palette.primary.to_gpui_rgb()
                    } else {
                        theme.palette.foreground.to_gpui_rgb()
                    })
                    .text_xs()
                    .font_weight(if is_active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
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
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(theme.palette.accent.with_alpha(0.18))
                .border_1()
                .border_color(theme.palette.accent.with_alpha(0.45))
                .text_color(theme.palette.accent.to_gpui_rgb())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(cx.listener(|this, _, _, _| {
                    this.app.dispatch(AppCommand::SyncInventoryNow);
                }))
                .child(ui_icon(IconName::RefreshCw, 12.0, theme.palette.accent))
                .child("Sync Now"),
        );

        let game_txt = if let Some(pid) = tel.telemetry_health.game_pid {
            format!("Warframe Live (PID {pid})")
        } else {
            "Warframe Not Running".to_owned()
        };

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(10.0))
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
                    .child(status_pill(
                        game_txt,
                        if tel.telemetry_health.game_running {
                            theme.palette.success
                        } else {
                            theme.palette.muted
                        },
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.palette.muted.to_gpui_rgb())
                            .child(tel.telemetry_health.memory_read_status.clone()),
                    ),
            )
            .into_any_element()
    }

    fn render_titlebar(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let cfg = store.config.read(cx).snapshot().clone();
        let tel = store.telemetry.read(cx).snapshot().clone();
        let alerts = store.alerts.read(cx).snapshot().clone();
        let inv = store.inventory.read(cx).snapshot().clone();
        let mkt = store.market.read(cx).snapshot().clone();
        let cat = store.catalog.read(cx).snapshot().clone();

        let title = if cfg.safe_mode {
            self.i18n.t(MsgKey::AppSafeMode)
        } else {
            self.i18n.t(MsgKey::AppName)
        };
        let presence_pill = mkt
            .presence
            .as_ref()
            .map_or_else(|| "WFM Off".to_owned(), |p| format!("WFM {:?}", p.status));

        let mut center_strip = div().flex().flex_row().items_center().gap(px(10.0));

        if !inv.holdings.is_empty()
            || inv.currencies.platinum > 0
            || inv.currencies.regular_credits > 0
        {
            center_strip = center_strip
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .child(game_icon(
                            &cat,
                            "platinum",
                            IconName::Coins,
                            15.0,
                            theme.semantic.currency_plat,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.semantic.currency_plat.to_gpui_rgb())
                                .child(format!("{}p", format_int(inv.currencies.platinum))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .child(game_icon(
                            &cat,
                            "ducats",
                            IconName::Sparkles,
                            15.0,
                            theme.semantic.currency_ducats,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.semantic.currency_ducats.to_gpui_rgb())
                                .child(format!("{}d", format_int(inv.currencies.ducats))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(theme.palette.elevated.to_gpui_rgb())
                        .child(game_icon(
                            &cat,
                            "credits",
                            IconName::Coins,
                            15.0,
                            theme.semantic.currency_credits,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.semantic.currency_credits.to_gpui_rgb())
                                .child(format!(
                                    "{} cr",
                                    format_compact(inv.currencies.regular_credits)
                                )),
                        ),
                );
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(46.0))
            .flex_shrink_0()
            .px(px(14.0))
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_b_1()
            .border_color(theme.hairline_border())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(26.0))
                            .rounded(px(7.0))
                            .bg(theme.palette.primary.with_alpha(0.18))
                            .border_1()
                            .border_color(theme.palette.primary.with_alpha(0.45))
                            .child(ui_icon(IconName::Shield, 14.0, theme.palette.primary)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.palette.primary.to_gpui_rgb())
                            .child(title.to_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .ml(px(6.0))
                            .child(
                                div()
                                    .id("btn-back")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(24.0))
                                    .rounded(px(6.0))
                                    .bg(theme.palette.elevated.to_gpui_rgb())
                                    .hover(|s| {
                                        s.border_1()
                                            .border_color(theme.palette.primary.to_gpui_rgb())
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.history.back().is_some() {
                                            cx.notify();
                                        }
                                    }))
                                    .child(ui_icon(
                                        IconName::ChevronLeft,
                                        14.0,
                                        theme.palette.foreground,
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-fwd")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(24.0))
                                    .rounded(px(6.0))
                                    .bg(theme.palette.elevated.to_gpui_rgb())
                                    .hover(|s| {
                                        s.border_1()
                                            .border_color(theme.palette.primary.to_gpui_rgb())
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.history.forward().is_some() {
                                            cx.notify();
                                        }
                                    }))
                                    .child(ui_icon(
                                        IconName::ChevronRight,
                                        14.0,
                                        theme.palette.foreground,
                                    )),
                            ),
                    ),
            )
            .child(center_strip)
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
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(theme.palette.elevated.to_gpui_rgb())
                            .border_1()
                            .border_color(theme.palette.border.to_gpui_rgb())
                            .hover(|s| s.border_color(theme.palette.primary.to_gpui_rgb()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command_palette_open = !this.command_palette_open;
                                cx.notify();
                            }))
                            .child(ui_icon(IconName::Search, 12.0, theme.palette.muted))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child("Quick Jump"),
                            ),
                    )
                    .child(if cat.syncing {
                        status_pill("Syncing Catalog…", theme.palette.warning)
                    } else {
                        div()
                            .id("btn-sync-catalog")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, _| {
                                this.app.dispatch(AppCommand::RefreshCatalog);
                            }))
                            .child(status_pill(
                                format!("{} Items", format_compact(cat.item_count as i64)),
                                theme.palette.accent,
                            ))
                            .into_any_element()
                    })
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
                            .child(status_pill(
                                presence_pill,
                                if mkt.authenticated {
                                    theme.palette.success
                                } else {
                                    theme.palette.muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("btn-health")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(px(7.0))
                            .bg(theme.palette.elevated.to_gpui_rgb())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate(
                                    Route::Settings {
                                        category: SettingsCategory::About,
                                    },
                                    cx,
                                );
                            }))
                            .child(ui_icon(
                                if tel.network_health.offline {
                                    IconName::WifiOff
                                } else {
                                    IconName::Wifi
                                },
                                14.0,
                                if tel.network_health.offline {
                                    theme.palette.warning
                                } else {
                                    theme.palette.success
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("btn-bell")
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(7.0))
                            .bg(if self.notifications_open {
                                theme.palette.primary.with_alpha(0.18)
                            } else {
                                theme.palette.elevated.to_hsla()
                            })
                            .border_1()
                            .border_color(if self.notifications_open {
                                theme.palette.primary.with_alpha(0.45)
                            } else {
                                theme.palette.border.to_hsla()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notifications_open = !this.notifications_open;
                                if this.notifications_open {
                                    this.inspector = None;
                                }
                                cx.notify();
                            }))
                            .child(ui_icon(
                                if alerts.unread_count > 0 {
                                    IconName::BellDot
                                } else {
                                    IconName::Bell
                                },
                                14.0,
                                if alerts.unread_count > 0 {
                                    theme.palette.primary
                                } else {
                                    theme.palette.foreground
                                },
                            ))
                            .child(if alerts.unread_count > 0 {
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.palette.primary.to_gpui_rgb())
                                    .child(alerts.unread_count.to_string())
                                    .into_any_element()
                            } else {
                                div().into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let cfg = store.config.read(cx).snapshot().clone();
        let cat = store.catalog.read(cx).snapshot().clone();
        let active_id = self.history.current().sidebar_id();
        let (width, rail) = self.sidebar_layout();

        let mut nav_scroll = div()
            .id("sidebar-nav-scroll")
            .flex_1()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(10.0))
            .px(px(8.0));

        for id in cfg.workspaces.active().nav_entries() {
            let Some(route) = Route::from_sidebar_id(id) else {
                continue;
            };
            let row = nav_entry_row(theme, &cat, &self.i18n, id, active_id == Some(id), rail)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate(route.clone(), cx);
                }));
            nav_scroll = nav_scroll.child(row);
        }

        let settings_btn = nav_entry_row(
            theme,
            &cat,
            &self.i18n,
            "settings",
            active_id == Some("settings"),
            rail,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.navigate(
                Route::Settings {
                    category: SettingsCategory::General,
                },
                cx,
            );
        }));

        let mut collapse_btn = div()
            .id("nav-collapse")
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .when(rail, Styled::justify_center)
            .gap(px(12.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(7.0))
            .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
            .on_click(cx.listener(|this, _, _, cx| {
                let collapsed = !this.sidebar_collapsed;
                this.set_sidebar_collapsed(collapsed, cx);
            }))
            .child(ui_icon(
                if rail {
                    IconName::PanelLeftOpen
                } else {
                    IconName::PanelLeftClose
                },
                20.0,
                theme.palette.muted,
            ));
        if !rail {
            collapse_btn = collapse_btn.child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.palette.muted.to_gpui_rgb())
                    .child(self.i18n.t(MsgKey::NavCollapse).to_owned()),
            );
        }

        let footer = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(8.0))
            .border_t_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(settings_btn)
            .child(collapse_btn);

        let panel = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(width))
            .h_full()
            .bg(theme.bg_deep().to_gpui_rgb())
            .child(nav_scroll)
            .child(footer);

        let dragging = self.sidebar_drag_x.is_some();
        let grip = div()
            .id("sidebar-grip")
            .flex_shrink_0()
            .w(px(5.0))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_r_1()
            .border_color(theme.hairline_border())
            .when(dragging, |d| d.bg(theme.palette.primary.to_gpui_rgb()))
            .hover(|s| s.bg(theme.palette.primary.to_gpui_rgb()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        this.sidebar_drag_x = None;
                        this.set_sidebar_expanded(SIDEBAR_WIDTH_DEFAULT, cx);
                    }
                }),
            )
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| SidebarResizeGhost));

        div()
            .flex()
            .flex_row()
            .flex_shrink_0()
            .h_full()
            .child(panel)
            .child(grip)
            .into_any_element()
    }

    fn render_tab_pill(
        id: String,
        label: String,
        active: bool,
        theme: &WarMonTheme,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .cursor_pointer()
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(if active {
                theme.palette.primary.with_alpha(0.18)
            } else {
                theme.palette.surface.to_hsla()
            })
            .border_1()
            .border_color(if active {
                theme.palette.primary.with_alpha(0.45)
            } else {
                theme.palette.border.to_hsla()
            })
            .text_xs()
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                theme.palette.primary.to_gpui_rgb()
            } else {
                theme.palette.foreground.to_gpui_rgb()
            })
            .hover(|s| {
                if active {
                    s
                } else {
                    s.bg(theme.palette.elevated.to_gpui_rgb())
                }
            })
            .child(label)
    }

    fn render_active_view(
        &mut self,
        theme: &WarMonTheme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<String>) {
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

        if catalog_state.item_count != self.last_catalog_count {
            self.last_catalog_count = catalog_state.item_count;
            self.requested_icons.clear();
        }

        match self.history.current().clone() {
            Route::Setup => {
                let finish_cfg = cfg_state.config.clone();
                let mut setup_col =
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .child(setup::render_setup_view(
                            self.setup_step,
                            &cfg_state,
                            &tel_state,
                            theme,
                            &self.i18n,
                        ));
                if self.setup_step == 1 {
                    setup_col = setup_col.child(div().max_w(px(820.0)).child(
                        Self::render_inventory_source_bar(
                            "setup", &cfg_state, &tel_state, theme, cx,
                        ),
                    ));
                }
                let el = setup_col
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("setup-prev")
                                    .cursor_pointer()
                                    .px(px(14.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .bg(theme.palette.elevated.to_gpui_rgb())
                                    .border_1()
                                    .border_color(theme.palette.border.to_gpui_rgb())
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
                                    .px(px(14.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .bg(theme.palette.primary.to_gpui_rgb())
                                    .text_color(theme.palette.background.to_gpui_rgb())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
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
                    .into_any_element();
                (el, Vec::new())
            }
            Route::World { tab } => {
                let tabs = [
                    (WorldTab::World, self.i18n.t(MsgKey::WorldTabWorld)),
                    (WorldTab::Arbis, self.i18n.t(MsgKey::WorldTabArbis)),
                    (WorldTab::Dailies, self.i18n.t(MsgKey::WorldTabDailies)),
                    (WorldTab::Baro, self.i18n.t(MsgKey::WorldTabBaro)),
                ];
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .items_center();
                for (t, lbl) in tabs {
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("world-tab-{lbl}"),
                            lbl.to_owned(),
                            t == tab,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::World { tab: t }, cx);
                        })),
                    );
                }
                let refresh_btn = div()
                    .id("world-refresh")
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .border_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .text_xs()
                    .on_click(cx.listener(|this, _, _, _| {
                        this.app.dispatch(AppCommand::RefreshWorldState);
                    }))
                    .child(ui_icon(IconName::RefreshCw, 12.0, theme.palette.accent))
                    .child(self.i18n.t(MsgKey::ActionRefresh).to_owned())
                    .into_any_element();

                let dailies_search_slot = Self::render_search_box(&self.dailies_search, theme);
                let dailies_custom_slot = div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.hairline_border())
                    .child(Input::new(&self.dailies_custom_input).appearance(false))
                    .into_any_element();
                let (world_body, icon_keys) = world::render_world_view(
                    tab,
                    &world_state,
                    &inv_state,
                    &catalog_state,
                    &self.view_states.world,
                    dailies_search_slot,
                    dailies_custom_slot,
                    now_sec,
                    theme,
                    &self.i18n,
                    cx,
                );
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header_with_icon(
                        sidebar_icon_el(&catalog_state, "world", 22.0, theme.palette.primary),
                        "World State & Timers",
                        "Live planetary cycles, Void Fissures, Arbitration schedule, Dailies, and Baro Ki'Teer",
                        Some(refresh_btn),
                        theme,
                    ))
                    .child(bar)
                    .child(world_body)
                    .into_any_element();
                (el, icon_keys)
            }
            Route::Wiki { mode } => {
                let modes = [
                    (WikiSearchMode::Item, self.i18n.t(MsgKey::WikiModeItem)),
                    (WikiSearchMode::Place, self.i18n.t(MsgKey::WikiModePlace)),
                    (WikiSearchMode::Enemy, self.i18n.t(MsgKey::WikiModeEnemy)),
                ];
                let mut bar = div().flex().flex_row().gap(px(8.0));
                for (m, lbl) in modes {
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("wiki-mode-{lbl}"),
                            lbl.to_owned(),
                            m == mode,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::Wiki { mode: m }, cx);
                            let q = this.wiki_search.read(cx).value().to_string();
                            this.trigger_wiki_search(q, cx);
                        })),
                    );
                }
                let search_slot = Self::render_search_box(&self.wiki_search, theme);
                let (wiki_el, icons) = wiki::render_wiki_view(
                    mode,
                    &catalog_state,
                    &self.wiki_result,
                    search_slot,
                    theme,
                    &self.i18n,
                    cx,
                );
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header(
                        IconName::BookOpen,
                        "Offline Wiki & Drop Tables",
                        "Instant local FTS5 search across items, relics, mission rotations, and enemy drops",
                        None,
                        theme,
                    ))
                    .child(bar)
                    .child(wiki_el)
                    .into_any_element();
                (el, icons)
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
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("settings-cat-{lbl}"),
                            lbl.to_owned(),
                            c == category,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::Settings { category: c }, cx);
                        })),
                    );
                }
                let mut col = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header(
                        IconName::Settings,
                        "Settings",
                        "Configure WarMon appearance, read-only inventory sync, overlays, notifications, and diagnostics",
                        None,
                        theme,
                    ))
                    .child(bar);
                if category == SettingsCategory::Inventory {
                    col = col.child(Self::render_inventory_source_bar(
                        "settings-inv",
                        &cfg_state,
                        &tel_state,
                        theme,
                        cx,
                    ));
                }
                col = col.child(settings::render_settings_view(
                    category,
                    &cfg_state,
                    &tel_state,
                    &alerts_state,
                    theme,
                    &self.i18n,
                    cx,
                ));
                (col.into_any_element(), Vec::new())
            }
            Route::Dashboard => (
                dashboard::render_dashboard_view(
                    &world_state,
                    &inv_state,
                    &catalog_state,
                    &mkt_state,
                    &runs_state,
                    &cfg_state,
                    now_sec,
                    theme,
                ),
                Vec::new(),
            ),
            Route::Inventory => {
                let search_slot = Self::render_search_box(&self.inv_search, theme);
                let (inv_el, icons) = inventory::render_inventory_view(
                    &inv_state,
                    &catalog_state,
                    &self.view_states.inventory,
                    search_slot,
                    theme,
                    &self.i18n,
                    cx,
                );
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header_with_icon(
                        sidebar_icon_el(&catalog_state, "inventory", 22.0, theme.palette.primary),
                        "Inventory",
                        "Browse synced holdings, Safe-to-Sell quantities, Ducat values, and crafting usage",
                        None,
                        theme,
                    ))
                    .child(Self::render_inventory_source_bar(
                        "inv-view", &cfg_state, &tel_state, theme, cx,
                    ))
                    .child(inv_el)
                    .into_any_element();
                (el, icons)
            }
            Route::Foundry => {
                let search_slot = Self::render_search_box(&self.foundry_search, theme);
                foundry::render_foundry_view(
                    &inv_state,
                    &catalog_state,
                    &cfg_state,
                    &mut self.view_states.foundry,
                    search_slot,
                    now_sec,
                    theme,
                    &self.i18n,
                    cx,
                )
            }
            Route::Mastery => {
                let search_slot = Self::render_search_box(&self.mastery_search, theme);
                mastery::render_mastery_view(
                    &inv_state,
                    &catalog_state,
                    &mut self.view_states.mastery,
                    search_slot,
                    theme,
                    &self.i18n,
                    cx,
                )
            }
            Route::Syndicates => (
                syndicates::render_syndicates_view(&inv_state, &catalog_state, theme),
                Vec::new(),
            ),
            Route::Missions => (
                missions::render_missions_view(
                    &runs_state,
                    &catalog_state,
                    &cfg_state,
                    theme,
                    &self.i18n,
                ),
                Vec::new(),
            ),
            Route::Relics => {
                let search_slot = Self::render_search_box(&self.relics_search, theme);
                (
                    relics::render_relics_view(
                        &inv_state,
                        &catalog_state,
                        &mut self.view_states.relics,
                        search_slot,
                        theme,
                        cx,
                    ),
                    Vec::new(),
                )
            }
            Route::Rivens => {
                let search_slot = Self::render_search_box(&self.rivens_search, theme);
                (
                    rivens::render_rivens_view(
                        &inv_state,
                        &catalog_state,
                        &self.view_states.rivens,
                        search_slot,
                        theme,
                        cx,
                    ),
                    Vec::new(),
                )
            }
            Route::Market { tab } => {
                let tabs = [
                    (MarketTab::Browse, "Browse"),
                    (MarketTab::Sell, "Sell"),
                    (MarketTab::Buy, "Buy"),
                    (MarketTab::MyRivens, "My Rivens"),
                    (MarketTab::Alerts, "Alerts"),
                ];
                let mut bar = div().flex().flex_row().flex_wrap().gap(px(6.0));
                for (t, lbl) in tabs {
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("mkt-tab-{lbl}"),
                            lbl.to_owned(),
                            t == tab,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::Market { tab: t }, cx);
                        })),
                    );
                }
                let search_slot = Self::render_search_box(&self.market_search, theme);
                let (mkt_el, icons) = market::render_market_view(
                    tab,
                    &mkt_state,
                    &inv_state,
                    &catalog_state,
                    &alerts_state,
                    &self.view_states.market_search,
                    search_slot,
                    theme,
                    cx,
                );
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header_with_icon(
                        sidebar_icon_el(&catalog_state, "market", 22.0, theme.palette.primary),
                        "Warframe.Market",
                        "Browse tradables, manage inventory-backed orders, and monitor market alerts",
                        None,
                        theme,
                    ))
                    .child(bar)
                    .child(mkt_el)
                    .into_any_element();
                (el, icons)
            }
            Route::MarketAnalysis => (
                market_analysis::render_market_analysis_view(
                    &mkt_state,
                    &inv_state,
                    &catalog_state,
                    self.view_states.market_analysis_range,
                    theme,
                    cx,
                ),
                Vec::new(),
            ),
            Route::Stats { tab } => {
                let tabs = [
                    (StatsTab::Tracking, "Wealth Tracking"),
                    (StatsTab::Personal, "Personal & Loadout"),
                ];
                let mut bar = div().flex().flex_row().gap(px(6.0));
                for (t, lbl) in tabs {
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("stats-tab-{lbl}"),
                            lbl.to_owned(),
                            t == tab,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(Route::Stats { tab: t }, cx);
                        })),
                    );
                }
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header_with_icon(
                        sidebar_icon_el(&catalog_state, "stats", 22.0, theme.palette.primary),
                        "Stats & Wealth History",
                        "Gap-honest daily wealth tracking, anti-double-count trades, and active loadout showcase",
                        None,
                        theme,
                    ))
                    .child(bar)
                    .child(stats::render_stats_view(
                        tab,
                        &inv_state,
                        &catalog_state,
                        &mkt_state,
                        &runs_state,
                        theme,
                    ))
                    .into_any_element();
                (el, Vec::new())
            }
            Route::RunAnalysis { tab, .. } => {
                let tabs = [
                    (RunAnalysisTab::Arbitrations, "Arbitrations"),
                    (RunAnalysisTab::ProfitTaker, "Profit-Taker"),
                ];
                let mut bar = div().flex().flex_row().gap(px(6.0));
                for (t, lbl) in tabs {
                    bar = bar.child(
                        Self::render_tab_pill(
                            format!("runs-tab-{lbl}"),
                            lbl.to_owned(),
                            t == tab,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate(
                                Route::RunAnalysis {
                                    tab: t,
                                    run_id: None,
                                    node_filter: None,
                                },
                                cx,
                            );
                        })),
                    );
                }
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(page_header_with_icon(
                        sidebar_icon_el(&catalog_state, "run_analysis", 22.0, theme.palette.primary),
                        "Run Analysis",
                        "Host-only Arbitration Vitus Luck analytics and Profit-Taker 4-phase splits",
                        None,
                        theme,
                    ))
                    .child(bar)
                    .child(run_analysis::render_run_analysis_view(
                        tab,
                        &runs_state,
                        &catalog_state,
                        theme,
                    ))
                    .into_any_element();
                (el, Vec::new())
            }
        }
    }

    fn render_command_palette(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let cat = cx.global::<UiStore>().catalog.read(cx).snapshot().clone();
        let q = self.palette_query.trim().to_ascii_lowercase();
        let all_routes = [
            ("dashboard", "Command Center / Dashboard"),
            ("world", "World State & Timers"),
            ("inventory", "Inventory"),
            ("foundry", "Foundry"),
            ("mastery", "Mastery"),
            ("relics", "Relic Planner & Ducatonator"),
            ("rivens", "Rivens"),
            ("syndicates", "Syndicates"),
            ("market", "Warframe.Market"),
            ("market_analysis", "Market Analysis"),
            ("stats", "Stats & Wealth"),
            ("missions", "Missions"),
            ("run_analysis", "Run Analysis"),
            ("wiki", "Offline Wiki"),
            ("settings", "Settings"),
        ];

        let mut list = div().flex().flex_col().gap(px(4.0));
        for (id, name) in all_routes {
            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) && !id.contains(&q) {
                continue;
            }
            let Some(route) = Route::from_sidebar_id(id) else {
                continue;
            };
            list = list.child(
                div()
                    .id(format!("pal-route-{id}"))
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .hover(|s| s.bg(theme.palette.elevated.to_gpui_rgb()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(route.clone(), cx);
                    }))
                    .child(sidebar_icon_el(&cat, id, 16.0, theme.palette.primary))
                    .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(name)),
            );
        }

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(72.0))
            .bg(theme.palette.background.with_alpha(0.72))
            .child(
                div()
                    .w(px(520.0))
                    .max_h(px(460.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.palette.surface.to_gpui_rgb())
                    .border_1()
                    .border_color(theme.palette.primary.with_alpha(0.45))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .child(Self::render_search_box(&self.palette_search, theme)),
                            )
                            .child(
                                div()
                                    .id("pal-close")
                                    .cursor_pointer()
                                    .p(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(theme.palette.elevated.to_gpui_rgb())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.command_palette_open = false;
                                        cx.notify();
                                    }))
                                    .child(ui_icon(IconName::X, 14.0, theme.palette.muted)),
                            ),
                    )
                    .child(
                        div()
                            .id("palette-list-scroll")
                            .overflow_y_scroll()
                            .max_h(px(360.0))
                            .child(list),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ShellRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `on_drop` only fires when the release lands over the body; a release anywhere else
        // (past the window edge, over the titlebar) still ends GPUI's drag, so commit it here.
        if self.sidebar_drag_x.is_some() && !cx.has_active_drag() {
            cx.defer_in(window, |this, _, cx| this.finish_sidebar_drag(cx));
        }
        let theme = cx.global::<WarMonTheme>().clone();
        let is_setup = matches!(self.history.current(), Route::Setup);

        let (active_view_el, missing_icons) = self.render_active_view(&theme, cx);
        if !missing_icons.is_empty() {
            self.enqueue_missing_icons(missing_icons);
        }

        let mut body = div()
            .id("shell-body")
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .on_drag_move(
                cx.listener(|this, e: &DragMoveEvent<SidebarResize>, _, cx| {
                    // Centre of the 5px grip under the pointer, so the edge doesn't jump on grab.
                    let x = f32::from(e.event.position.x - e.bounds.left()) - 2.5;
                    this.sidebar_drag_x = Some(x);
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, _: &SidebarResize, _, cx| {
                this.finish_sidebar_drag(cx);
            }));

        if !is_setup {
            body = body.child(self.render_sidebar(&theme, cx));
        }

        // Native scrollable main viewport — fixes clipping across every single view!
        let content = div()
            .id("main-content-scroll")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p(px(20.0))
            .child(active_view_el);
        body = body.child(content);

        if self.notifications_open {
            let alerts = cx.global::<UiStore>().alerts.read(cx).snapshot().clone();
            let mut list = div().flex().flex_col().gap(px(8.0));
            if alerts.notification_log.is_empty() {
                list = list.child(
                    div()
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child("No notifications recorded yet."),
                );
            } else {
                for item in alerts.notification_log.iter().take(40) {
                    list = list.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.palette.elevated.to_gpui_rgb())
                            .border_1()
                            .border_color(theme.palette.border.to_gpui_rgb())
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(item.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.muted.to_gpui_rgb())
                                    .child(format!(
                                        "[{}] {}",
                                        item.source,
                                        item.body.as_deref().unwrap_or("")
                                    )),
                            ),
                    );
                }
            }

            let panel = div()
                .w(px(350.0))
                .flex_shrink_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_l_1()
                .border_color(theme.palette.border.to_gpui_rgb())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .p(px(14.0))
                        .border_b_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .child("Notifications"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("btn-mark-read")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, _| {
                                            this.app.dispatch(AppCommand::MarkAllNotificationsRead);
                                        }))
                                        .child(status_pill("Mark Read", theme.palette.accent)),
                                )
                                .child(
                                    div()
                                        .id("btn-quick-snooze")
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, _| {
                                            this.app.dispatch(AppCommand::SetQuickSnoozeMinutes(
                                                Some(30),
                                            ));
                                        }))
                                        .child(status_pill("Snooze 30m", theme.palette.warning)),
                                )
                                .child(
                                    div()
                                        .id("btn-close-notifs")
                                        .cursor_pointer()
                                        .p(px(4.0))
                                        .rounded(px(4.0))
                                        .hover(|s| s.bg(theme.palette.elevated.to_gpui_rgb()))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notifications_open = false;
                                            cx.notify();
                                        }))
                                        .child(ui_icon(IconName::X, 14.0, theme.palette.muted)),
                                ),
                        ),
                )
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .text_xs()
                        .text_color(theme.palette.muted.to_gpui_rgb())
                        .child(format!("Gate: {}", alerts.health.active_gate_state)),
                )
                .child(
                    div()
                        .id("notif-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .px(px(14.0))
                        .pb(px(14.0))
                        .child(list),
                );
            body = body.child(panel);
        } else if let Some(ref target) = self.inspector {
            let catalog_snap = cx.global::<UiStore>().catalog.read(cx).snapshot().clone();
            let panel = div()
                .w(px(380.0))
                .flex_shrink_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_l_1()
                .border_color(theme.palette.border.to_gpui_rgb())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .p(px(14.0))
                        .border_b_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.primary.to_gpui_rgb())
                                .child("Inspector"),
                        )
                        .child(
                            div()
                                .id("btn-close-inspector")
                                .cursor_pointer()
                                .p(px(4.0))
                                .rounded(px(6.0))
                                .hover(|s| s.bg(theme.palette.elevated.to_gpui_rgb()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.inspector = None;
                                    cx.notify();
                                }))
                                .child(ui_icon(IconName::X, 14.0, theme.palette.muted)),
                        ),
                )
                .child(
                    div()
                        .id("inspector-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .p(px(14.0))
                        .child(render_inspector_body(target, &catalog_snap, &theme)),
                );
            body = body.child(panel);
        }

        let mut root = div()
            .relative()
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
                    .absolute()
                    .bottom(px(16.0))
                    .right(px(16.0))
                    .max_w(px(520.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(theme.palette.elevated.to_gpui_rgb())
                    .border_1()
                    .border_color(theme.strong_border())
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(div().flex_shrink_0().child(ui_icon(
                                IconName::Info,
                                13.0,
                                theme.palette.primary,
                            )))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.palette.foreground.to_gpui_rgb())
                                    .child(toast.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("toast-dismiss")
                            .cursor_pointer()
                            .flex_shrink_0()
                            .p(px(2.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(theme.palette.surface.to_gpui_rgb()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toast_seq = this.toast_seq.wrapping_add(1);
                                this.last_toast = None;
                                cx.notify();
                            }))
                            .child(ui_icon(IconName::X, 12.0, theme.palette.muted)),
                    ),
            );
        }

        if self.command_palette_open {
            root = root.child(self.render_command_palette(&theme, cx));
        }

        root
    }
}

/// Drag payload for the **Sidebar** resize grip.
struct SidebarResize;

/// Invisible drag preview; the **Sidebar** itself follows the pointer.
struct SidebarResizeGhost;

impl Render for SidebarResizeGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// One **Nav Entry** row, styled like WFHelper: accent glow plus an inset left bar when active.
fn nav_entry_row(
    theme: &WarMonTheme,
    cat: &warmon_app::CatalogState,
    i18n: &I18n,
    id: &'static str,
    is_active: bool,
    rail: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.palette.primary;
    let mut row = div()
        .id(format!("nav-{id}"))
        .relative()
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .when(rail, Styled::justify_center)
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(7.0))
        .when(is_active, |d| d.bg(accent.with_alpha(0.15)))
        .when(!is_active, |d| {
            d.hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
        })
        .child(sidebar_icon_el(
            cat,
            id,
            22.0,
            if is_active {
                accent
            } else {
                theme.palette.muted
            },
        ));
    if is_active && !rail {
        row = row.child(
            div()
                .absolute()
                .left_0()
                .top(px(6.0))
                .bottom(px(6.0))
                .w(px(4.0))
                .rounded_r(px(3.0))
                .bg(accent.to_gpui_rgb()),
        );
    }
    if !rail {
        row = row.child(
            div()
                .text_sm()
                .font_weight(if is_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if is_active {
                    accent.to_gpui_rgb()
                } else {
                    theme.palette.foreground.to_gpui_rgb()
                })
                .child(sidebar_label(i18n, id).to_owned()),
        );
    }
    row
}

/// Cached official game icon key for a **Nav Entry**, when it has one.
fn sidebar_game_icon_key(id: &str) -> Option<&'static str> {
    match id {
        "inventory" => Some("nav_inventory"),
        "foundry" => Some("nav_foundry"),
        "mastery" => Some("nav_mastery"),
        "relics" => Some("nav_relics"),
        "rivens" => Some("nav_rivens"),
        "market" => Some("nav_market"),
        "market_analysis" => Some("nav_market_analysis"),
        "world" => Some("nav_world"),
        "syndicates" => Some("nav_syndicates"),
        "missions" => Some("nav_missions"),
        "run_analysis" => Some("nav_run_analysis"),
        "stats" => Some("nav_stats"),
        _ => None,
    }
}

/// Start decoding the disk-cached **Nav Entry** icons so the **Sidebar** paints them on its
/// first frame instead of a blank square.
fn predecode_sidebar_icons(cx: &mut Context<ShellRoot>) {
    let cat = cx.global::<UiStore>().catalog.read(cx).snapshot().clone();
    for key in DEFAULT_SIDEBAR_ORDER
        .iter()
        .filter_map(|&id| sidebar_game_icon_key(id))
    {
        if let Some(path) = cat.ui_icon_for(key) {
            let _ = cx.fetch_asset::<ImgResourceLoader>(&Resource::Path(path.as_path().into()));
        }
    }
}

fn sidebar_icon_el(
    catalog: &warmon_app::CatalogState,
    id: &str,
    size_px: f32,
    fallback_color: crate::theme::HexColor,
) -> AnyElement {
    if let Some(k) = sidebar_game_icon_key(id) {
        return game_icon(catalog, k, sidebar_icon(id), size_px, fallback_color);
    }
    ui_icon(sidebar_icon(id), size_px, fallback_color)
}

fn sidebar_icon(id: &str) -> IconName {
    match id {
        "dashboard" => IconName::LayoutDashboard,
        "inventory" => IconName::Package,
        "foundry" => IconName::Hammer,
        "mastery" => IconName::Award,
        "relics" => IconName::Sparkles,
        "rivens" => IconName::Gem,
        "market" => IconName::Store,
        "market_analysis" => IconName::TrendingUp,
        "world" => IconName::Globe,
        "syndicates" => IconName::Shield,
        "missions" => IconName::Crosshair,
        "run_analysis" => IconName::Activity,
        "stats" => IconName::ChartColumn,
        "wiki" => IconName::BookOpen,
        "settings" => IconName::Settings,
        _ => IconName::Layers,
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

/// Only subscribe to the 1-second `ClockSlice` on views that display live second countdowns
/// (`ADR-0006`) so dense views (`Inventory`, `Mastery`, `Relics`, `Rivens`, `Market`) stay at
/// `0%` idle CPU.
pub fn route_needs_live_clock(route: &Route) -> bool {
    matches!(
        route,
        Route::Dashboard | Route::World { .. } | Route::Foundry
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_subscription_only_enabled_on_live_countdown_views() {
        assert!(route_needs_live_clock(&Route::Dashboard));
        assert!(route_needs_live_clock(&Route::World {
            tab: WorldTab::World
        }));
        assert!(route_needs_live_clock(&Route::Foundry));
        assert!(!route_needs_live_clock(&Route::Inventory));
        assert!(!route_needs_live_clock(&Route::Mastery));
        assert!(!route_needs_live_clock(&Route::Relics));
        assert!(!route_needs_live_clock(&Route::Rivens));
        assert!(!route_needs_live_clock(&Route::Market {
            tab: MarketTab::Browse
        }));
    }
}
