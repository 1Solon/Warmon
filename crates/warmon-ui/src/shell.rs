//! Main WarMon GPUI shell: grouped icon sidebar, native scrolling, live `gpui-kit` search inputs,
//! Command Palette modal, Notification overlay drawer, and centered Item/Relic/Riven Detail Modal.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext, Context, CursorStyle, Decorations, DragMoveEvent, Entity,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Render, ScrollHandle, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    WindowControlArea, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::window_paddings;
use warmon_app::{AppCommand, AppEvent, AppHandle, WikiSearchMode, WikiSearchResult};
use warmon_domain::{AppConfig, InventorySource, NavEntry, SidebarSize, SidebarState};

use crate::components::{
    ButtonVariant, InspectorTarget, action_button, compact_action_button, filter_chip, ghost_tab,
    icon_button, inspector_modal_title, render_inspector_body, status_pill, tinted_svg_sized,
    toolbar_button, toolbar_row, ui_icon, vertical_scrollbar, view_header,
};
use crate::i18n::{I18n, MsgKey};
use crate::nav::{nav_icon, nav_look, predecode_nav_icons};
use crate::router::{MarketTab, Route, RouteHistory, SettingsCategory, StatsTab, WorldTab};
use crate::store::UiStore;
use crate::theme::WarMonTheme;
use crate::views::{
    ViewStates, dashboard, foundry, inventory, market, market_analysis, mastery, missions, relics,
    rivens, settings, setup, stats, syndicates, wiki, world,
};

const TOAST_AUTO_DISMISS: Duration = Duration::from_secs(5);
const ICON_RETRY_COOLDOWN: Duration = Duration::from_secs(30);

/// Tracks outstanding icon hydration requests so completed keys can be re-requested immediately
/// after cache eviction and transiently failed downloads can be retried after a bounded cooldown.
#[derive(Debug)]
struct IconRequestTracker {
    in_flight: HashMap<String, Instant>,
    retry_cooldown: Duration,
}

impl IconRequestTracker {
    fn new(retry_cooldown: Duration) -> Self {
        Self {
            in_flight: HashMap::new(),
            retry_cooldown,
        }
    }

    /// Clear keys that have now arrived in `present_icons` (so future eviction allows immediate
    /// re-request) and expire entries older than `retry_cooldown` (so transient failures retry).
    fn reconcile(&mut self, present_icons: &HashMap<String, PathBuf>, now: Instant) {
        let cooldown = self.retry_cooldown;
        self.in_flight.retain(|key, requested_at| {
            !present_icons.contains_key(key)
                && now.saturating_duration_since(*requested_at) < cooldown
        });
    }

    fn clear(&mut self) {
        self.in_flight.clear();
    }

    /// Select up to `max_batch` keys that are not currently in flight and mark them pending.
    fn take_batch(&mut self, keys: Vec<String>, now: Instant, max_batch: usize) -> Vec<String> {
        let mut batch = Vec::new();
        for key in keys {
            if !self.in_flight.contains_key(&key) {
                self.in_flight.insert(key.clone(), now);
                batch.push(key);
                if batch.len() >= max_batch {
                    break;
                }
            }
        }
        batch
    }
}

/// Compute the earliest future Foundry completion timestamp and sleep delay for Mastery cache
/// invalidation without waking on a 1 s clock while Mastery is idle.
fn next_pending_completion_delay(
    pending: &[warmon_domain::PendingRecipe],
    now_ms: i64,
) -> Option<(i64, Duration)> {
    let earliest_ms = pending
        .iter()
        .map(|p| p.completion_at_ms)
        .filter(|&ts| ts > now_ms)
        .min()?;
    let delta_ms = (earliest_ms - now_ms).max(0) as u64;
    // Pad by 100 ms so wall-clock seconds have crossed `completion_at_ms` on wakeup.
    Some((
        earliest_ms,
        Duration::from_millis(delta_ms.saturating_add(100)),
    ))
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub struct ShellRoot {
    app: Arc<AppHandle>,
    i18n: I18n,
    history: RouteHistory,
    /// The **Sidebar** as the shell shows it; the source of truth written to the **Workspace**.
    sidebar: SidebarState,
    /// Live pointer x (px) while the **Sidebar** resize grip is being dragged.
    sidebar_drag_x: Option<f32>,
    /// Armed on left mouse-down over the custom titlebar on non-Windows so pointer drag triggers
    /// `window.start_window_move()` without swallowing double-click maximize.
    titlebar_drag_armed: bool,
    command_palette_open: bool,
    notifications_open: bool,
    setup_step: usize,
    wiki_result: WikiSearchResult,
    inspector: Option<InspectorTarget>,
    last_toast: Option<String>,
    toast_seq: u64,
    clock_subscribed: bool,
    pub view_states: ViewStates,
    main_scroll: ScrollHandle,
    inspector_scroll: ScrollHandle,
    notifications_scroll: ScrollHandle,
    requested_icons: IconRequestTracker,
    last_catalog_count: usize,
    mastery_next_completion_ms: Option<i64>,
    mastery_expiry_task: Option<Task<()>>,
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
    last_persisted_window_state: Option<crate::window_bounds::CapturedWindowState>,
    bounds_save_task: Option<Task<()>>,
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
        let i18n = cx
            .try_global::<I18n>()
            .cloned()
            .unwrap_or_else(|| I18n::new(initial_cfg.config.ui_locale.clone()));
        predecode_nav_icons(cx);

        cx.observe(&store.world, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.catalog, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.telemetry, |_, _, cx| cx.notify())
            .detach();
        cx.observe(&store.config, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.alerts, |_, _, cx| cx.notify()).detach();
        cx.observe(&store.inventory, |this, _, cx| {
            this.sync_mastery_completion_timer(cx);
            cx.notify();
        })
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

        let inv_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let foundry_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let mastery_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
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
                    this.view_states
                        .inventory
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&foundry_search, window, {
            let input = foundry_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.foundry.search_query = input.read(cx).value().to_string();
                    this.view_states
                        .foundry
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&mastery_search, window, {
            let input = mastery_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.mastery.search_query = input.read(cx).value().to_string();
                    this.view_states
                        .mastery
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&relics_search, window, {
            let input = relics_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.relics.search_query = input.read(cx).value().to_string();
                    this.view_states
                        .relics
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&rivens_search, window, {
            let input = rivens_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.rivens.search_query = input.read(cx).value().to_string();
                    this.view_states
                        .rivens
                        .scroll_handle
                        .scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }
        }));
        subscriptions.push(cx.subscribe_in(&market_search, window, {
            let input = market_search.clone();
            move |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.view_states.market_search = input.read(cx).value().to_string();
                    this.view_states
                        .market_browse_scroll
                        .scroll_to_item(0, ScrollStrategy::Top);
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
        subscriptions.push(cx.observe_window_bounds(window, |this, window, cx| {
            this.schedule_window_bounds_persist(window, cx);
        }));
        subscriptions.push(cx.observe_window_display(window, |this, window, cx| {
            this.schedule_window_bounds_persist(window, cx);
        }));

        let weak_close = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = weak_close.update(cx, |view, cx| {
                view.flush_window_bounds(window, cx);
            });
            true
        });

        let last_persisted_window_state =
            crate::window_bounds::persisted_state_from_config(&initial_cfg.config);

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

        let mut shell = Self {
            app,
            i18n,
            history: RouteHistory::new(initial_route),
            sidebar: initial_cfg.workspaces.active().sidebar_state(),
            sidebar_drag_x: None,
            titlebar_drag_armed: false,
            command_palette_open: false,
            notifications_open: false,
            setup_step: 0,
            wiki_result: WikiSearchResult::default(),
            inspector: None,
            last_toast: None,
            toast_seq: 0,
            clock_subscribed: initial_clock,
            view_states: ViewStates::default(),
            main_scroll: ScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            notifications_scroll: ScrollHandle::new(),
            requested_icons: IconRequestTracker::new(ICON_RETRY_COOLDOWN),
            last_catalog_count: 0,
            mastery_next_completion_ms: None,
            mastery_expiry_task: None,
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
            last_persisted_window_state,
            bounds_save_task: None,
            _subscriptions: subscriptions,
        };
        shell.sync_mastery_completion_timer(cx);
        shell
    }

    fn schedule_window_bounds_persist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(crate::window_bounds::PERSIST_DEBOUNCE)
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.flush_window_bounds(window, cx);
            });
        }));
    }

    fn flush_window_bounds(&mut self, window: &Window, cx: &App) {
        let Some(captured) = crate::window_bounds::capture_main_window_state(window, cx) else {
            return;
        };
        if self.last_persisted_window_state.as_ref() == Some(&captured) {
            return;
        }
        self.last_persisted_window_state = Some(captured.clone());
        self.app.dispatch(AppCommand::SetMainWindowBounds {
            bounds: captured.bounds,
            presentation: captured.presentation,
            display_uuid: captured.display_uuid,
        });
    }

    pub fn dispatch(&self, cmd: AppCommand) {
        self.app.dispatch(cmd);
    }

    pub fn clear_inventory_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_states.inventory.search_query.clear();
        self.view_states
            .inventory
            .scroll_handle
            .scroll_to_item(0, ScrollStrategy::Top);
        self.inv_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    pub fn clear_mastery_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_states.mastery.search_query.clear();
        self.view_states
            .mastery
            .scroll_handle
            .scroll_to_item(0, ScrollStrategy::Top);
        self.mastery_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    pub fn open_item_in_market(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view_states.market_search.clone_from(&query);
        self.market_search
            .update(cx, |state, cx| state.set_value(query, window, cx));
        self.navigate(
            Route::Market {
                tab: MarketTab::Browse,
            },
            cx,
        );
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

    pub(crate) fn show_toast(&mut self, msg: String, cx: &mut Context<Self>) {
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

    fn has_open_view_popovers(&self) -> bool {
        self.view_states.inventory.filters_open
            || self.view_states.inventory.sort_menu_open
            || self.view_states.foundry.filters_open
            || self.view_states.mastery.filters_open
            || self.view_states.mastery.sort_menu_open
            || self.view_states.mastery.details_open
    }

    fn close_view_popovers(&mut self) {
        self.view_states.inventory.filters_open = false;
        self.view_states.inventory.sort_menu_open = false;
        self.view_states.foundry.filters_open = false;
        self.view_states.mastery.filters_open = false;
        self.view_states.mastery.sort_menu_open = false;
        self.view_states.mastery.details_open = false;
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.history.push(route);
        self.command_palette_open = false;
        self.close_view_popovers();
        self.main_scroll.set_offset(gpui::Point::default());
        self.sync_clock_subscription(cx);
        cx.notify();
    }

    fn sync_clock_subscription(&mut self, cx: &mut Context<Self>) {
        let needed = route_needs_live_clock(self.history.current());
        if needed != self.clock_subscribed {
            let clock = cx.global::<UiStore>().clock.clone();
            if needed {
                clock.update(cx, crate::store::ClockSlice::subscribe);
            } else {
                clock.update(cx, |c, _| c.unsubscribe());
            }
            self.clock_subscribed = needed;
        }
        self.sync_mastery_completion_timer(cx);
    }

    fn sync_mastery_completion_timer(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.history.current(), Route::Mastery) {
            self.mastery_next_completion_ms = None;
            self.mastery_expiry_task = None;
            return;
        }
        let inv = cx.global::<UiStore>().inventory.read(cx).snapshot().clone();
        let Some((target_ms, delay)) =
            next_pending_completion_delay(&inv.pending_recipes, current_epoch_ms())
        else {
            self.mastery_next_completion_ms = None;
            self.mastery_expiry_task = None;
            return;
        };
        if self.mastery_next_completion_ms == Some(target_ms) && self.mastery_expiry_task.is_some()
        {
            return;
        }
        self.mastery_next_completion_ms = Some(target_ms);
        self.mastery_expiry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |view, cx| {
                if view.mastery_next_completion_ms == Some(target_ms) {
                    view.mastery_next_completion_ms = None;
                    view.mastery_expiry_task = None;
                    view.sync_mastery_completion_timer(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub fn open_inspector(&mut self, target: InspectorTarget, cx: &mut Context<Self>) {
        self.notifications_open = false;
        self.close_view_popovers();
        self.inspector_scroll.set_offset(gpui::Point::default());
        self.inspector = Some(target);
        cx.notify();
    }

    pub fn set_theme_preset(&mut self, preset_id: &str, cx: &mut Context<Self>) {
        let next_theme = WarMonTheme::preset(preset_id);
        next_theme.sync_gpui_kit(cx);
        cx.set_global(next_theme);
        let owned = preset_id.to_owned();
        self.update_config_field(move |c| c.theme_preset = owned, cx);
        cx.refresh_windows();
    }

    pub fn update_config_field(
        &mut self,
        mutate: impl FnOnce(&mut AppConfig) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.app.patch_config(mutate);
        cx.notify();
    }

    pub fn update_overlay_config(
        &mut self,
        mutate: impl FnOnce(&mut warmon_domain::OverlayConfig) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.app.patch_overlay_config(mutate);
        cx.notify();
    }

    pub fn dispatch_app_command(&mut self, cmd: AppCommand, cx: &mut Context<Self>) {
        self.app.dispatch(cmd);
        cx.notify();
    }

    /// Show `state` and write it to the active **Workspace** via a sequential field-level patch
    /// so concurrent workspace/config edits never clobber one another.
    fn set_sidebar(&mut self, state: SidebarState, cx: &mut Context<Self>) {
        self.sidebar = state;
        self.app.patch_workspaces(move |workspaces| {
            workspaces.active_mut().set_sidebar_state(state);
        });
        cx.notify();
    }

    /// Commit the dragged width: snap to the **Rail** or save the new expanded width.
    fn finish_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(x) = self.sidebar_drag_x.take() {
            self.set_sidebar(self.sidebar.dragged_to(x), cx);
        }
    }

    /// How the **Sidebar** is shown right now, following a live drag.
    fn sidebar_size(&self) -> SidebarSize {
        match self.sidebar_drag_x {
            Some(x) => self.sidebar.dragged_to(x).size(),
            None => self.sidebar.size(),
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

    pub(crate) fn enqueue_missing_icons(&mut self, keys: Vec<String>) {
        let batch = self.requested_icons.take_batch(keys, Instant::now(), 120);
        if !batch.is_empty() {
            self.app.dispatch(AppCommand::EnsureIcons(batch));
        }
    }

    fn render_search_box(
        input: &Entity<InputState>,
        clear_btn: Option<AnyElement>,
        theme: &WarMonTheme,
    ) -> AnyElement {
        let mut box_el = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .h(px(36.0))
            .px(px(10.0))
            .rounded(theme.radius_md())
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_1()
            .border_color(theme.palette.border.to_gpui_rgb())
            .child(ui_icon(IconName::Search, 14.0, theme.palette.muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(input).appearance(false)),
            );
        if let Some(btn) = clear_btn {
            box_el = box_el.child(btn);
        }
        box_el.into_any_element()
    }

    fn render_clearable_search_box(
        input: &Entity<InputState>,
        clear_id: &'static str,
        has_query: bool,
        theme: &WarMonTheme,
        on_clear: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clear_btn = icon_button(
            clear_id,
            IconName::X,
            13.0,
            22.0,
            if has_query {
                theme.palette.foreground
            } else {
                theme.palette.muted
            },
            false,
            theme,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            on_clear(this, window, cx);
        }))
        .into_any_element();
        Self::render_search_box(input, Some(clear_btn), theme)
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
                filter_chip(
                    format!("{id_prefix}-src-{src:?}"),
                    lbl,
                    None,
                    is_active,
                    theme,
                )
                .on_click(cx.listener(move |this, _, _, _| {
                    this.app.dispatch(AppCommand::SetInventorySource(src));
                })),
            );
        }
        row = row.child(
            compact_action_button(
                format!("{id_prefix}-sync-now"),
                "Sync Now",
                Some(ui_icon(IconName::RefreshCw, 12.0, theme.palette.primary)),
                ButtonVariant::Primary,
                theme,
            )
            .h(px(28.0))
            .px(px(10.0))
            .on_click(cx.listener(|this, _, _, _| {
                this.app.dispatch(AppCommand::SyncInventoryNow);
            })),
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
            .rounded(theme.radius_lg())
            .bg(theme.palette.surface.to_gpui_rgb())
            .border_1()
            .border_color(theme.hairline_border())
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

    fn render_window_controls(
        &self,
        is_setup: bool,
        window: &Window,
        theme: &WarMonTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_windows = cfg!(target_os = "windows");
        let is_maximized = window.is_maximized();
        let rail = self.sidebar_size().is_rail();
        let can_back = self.history.can_go_back();
        let can_fwd = self.history.can_go_forward();
        let max_icon = if is_maximized {
            IconName::WindowRestore
        } else {
            IconName::WindowMaximize
        };

        let weak_self = cx.weak_entity();
        let make_win_btn = |id: &'static str,
                            icon: IconName,
                            area: WindowControlArea,
                            width_px: f32,
                            is_close: bool| {
            let weak_self = weak_self.clone();
            let hover_bg = if is_close {
                theme.palette.danger.to_gpui_rgb()
            } else {
                theme.palette.elevated.to_gpui_rgb()
            };
            let hover_fg = if is_close {
                theme.on_danger().to_gpui_rgb()
            } else {
                theme.palette.foreground.to_gpui_rgb()
            };
            div()
                .id(id)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .w(px(width_px))
                .h_full()
                .flex_shrink_0()
                .text_size(px(14.0))
                .text_color(theme.palette.foreground.with_alpha(0.78))
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .when(is_windows, |d| d.window_control_area(area))
                .when(!is_windows, move |d| {
                    d.on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        match area {
                            WindowControlArea::Min => window.minimize_window(),
                            WindowControlArea::Max => window.zoom_window(),
                            WindowControlArea::Close => {
                                let _ = weak_self.update(cx, |view, cx| {
                                    view.flush_window_bounds(window, cx);
                                });
                                window.remove_window();
                            }
                            WindowControlArea::Drag => {}
                        }
                    })
                })
                .child(icon)
        };

        // Stacked Warframe Monitor wordmark: `WARFRAME` with a stylized Orokin gold Lotus-wing `W`
        // above smaller, darker, centered `MONITOR`.
        let gold = theme.palette.primary;
        let wf_fg = theme.palette.foreground.to_gpui_rgb();
        let monitor_fg = theme.palette.muted.with_alpha(0.72);
        let wf_letter = |ch: &'static str| {
            div()
                .text_size(px(13.0))
                .line_height(px(13.0))
                .font_weight(FontWeight::BOLD)
                .text_color(wf_fg)
                .child(ch)
        };
        let wf_w = div()
            .flex()
            .items_center()
            .pt(px(0.5))
            .child(tinted_svg_sized("nav/warframe_w.svg", 15.0, 11.0, gold));

        let mut monitor_row = div().flex().flex_row().items_center().gap(px(2.0));
        for ch in ["M", "O", "N", "I", "T", "O", "R"] {
            monitor_row = monitor_row.child(
                div()
                    .text_size(px(7.5))
                    .line_height(px(8.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(monitor_fg)
                    .child(ch),
            );
        }

        let wordmark = div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(1.5))
            .pt(px(1.0))
            .h_full()
            .px(px(14.0))
            .flex_shrink_0()
            .window_control_area(WindowControlArea::Drag)
            .when(!is_windows, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, window, _| {
                        if e.click_count == 2 {
                            this.titlebar_drag_armed = false;
                            window.titlebar_double_click();
                        } else {
                            this.titlebar_drag_armed = true;
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, _| {
                        this.titlebar_drag_armed = false;
                    }),
                )
                .on_mouse_move(cx.listener(
                    |this, e: &MouseMoveEvent, window, _| {
                        if this.titlebar_drag_armed {
                            this.titlebar_drag_armed = false;
                            if e.pressed_button == Some(MouseButton::Left) {
                                window.start_window_move();
                            }
                        }
                    },
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(1.5))
                    .child(wf_w)
                    .child(wf_letter("A"))
                    .child(wf_letter("R"))
                    .child(wf_letter("F"))
                    .child(wf_letter("R"))
                    .child(wf_letter("A"))
                    .child(wf_letter("M"))
                    .child(wf_letter("E")),
            )
            .child(monitor_row);

        let nav_btn = |id: &'static str, icon: IconName, enabled: bool| {
            let fg_active = theme.palette.foreground.with_alpha(0.82);
            let fg_disabled = theme.palette.muted.with_alpha(0.32);
            let hover_bg = theme.palette.elevated.to_gpui_rgb();
            let hover_fg = theme.palette.foreground.to_gpui_rgb();
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(30.0))
                .h_full()
                .flex_shrink_0()
                .text_size(px(14.0))
                .text_color(if enabled { fg_active } else { fg_disabled })
                .when(enabled, move |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                })
                .child(icon)
        };

        let back_btn =
            nav_btn("win-btn-back", IconName::ChevronLeft, can_back).when(can_back, |d| {
                d.on_click(cx.listener(|this, _, _, cx| {
                    if this.history.back().is_some() {
                        this.command_palette_open = false;
                        this.close_view_popovers();
                        this.main_scroll.set_offset(gpui::Point::default());
                        this.sync_clock_subscription(cx);
                        cx.notify();
                    }
                }))
            });

        let fwd_btn =
            nav_btn("win-btn-forward", IconName::ChevronRight, can_fwd).when(can_fwd, |d| {
                d.on_click(cx.listener(|this, _, _, cx| {
                    if this.history.forward().is_some() {
                        this.command_palette_open = false;
                        this.close_view_popovers();
                        this.main_scroll.set_offset(gpui::Point::default());
                        this.sync_clock_subscription(cx);
                        cx.notify();
                    }
                }))
            });

        let nav_group = div()
            .flex()
            .flex_row()
            .items_stretch()
            .flex_shrink_0()
            .h_full()
            .border_l_1()
            .border_r_1()
            .border_color(theme.hairline_border())
            .child(back_btn)
            .child(fwd_btn);

        let controls = div()
            .flex()
            .flex_row()
            .items_stretch()
            .flex_shrink_0()
            .h_full()
            .border_l_1()
            .border_color(theme.hairline_border())
            .child(make_win_btn(
                "win-btn-min",
                IconName::WindowMinimize,
                WindowControlArea::Min,
                40.0,
                false,
            ))
            .child(make_win_btn(
                "win-btn-max",
                max_icon,
                WindowControlArea::Max,
                40.0,
                false,
            ))
            .child(make_win_btn(
                "win-btn-close",
                IconName::WindowClose,
                WindowControlArea::Close,
                42.0,
                true,
            ));

        let mut bar = div()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_stretch()
            .bg(theme.bg_deep().to_gpui_rgb())
            .border_b_1()
            .border_color(theme.hairline_border());

        if !is_setup {
            let collapse_icon = if rail {
                IconName::PanelLeftOpen
            } else {
                IconName::PanelLeftClose
            };
            bar = bar.child(
                div()
                    .id("win-btn-collapse")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(40.0))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(theme.hairline_border())
                    .text_size(px(16.0))
                    .text_color(theme.palette.foreground.with_alpha(0.78))
                    .hover(|s| {
                        s.bg(theme.palette.elevated.to_gpui_rgb())
                            .text_color(theme.palette.primary.to_gpui_rgb())
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_sidebar(this.sidebar.toggled(), cx);
                    }))
                    .child(collapse_icon),
            );
        }

        bar.child(wordmark)
            .child(nav_group)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag)
                    .when(!is_windows, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, window, _| {
                                if e.click_count == 2 {
                                    this.titlebar_drag_armed = false;
                                    window.titlebar_double_click();
                                } else {
                                    this.titlebar_drag_armed = true;
                                }
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseUpEvent, _, _| {
                                this.titlebar_drag_armed = false;
                            }),
                        )
                        .on_mouse_move(cx.listener(
                            |this, e: &MouseMoveEvent, window, _| {
                                if this.titlebar_drag_armed {
                                    this.titlebar_drag_armed = false;
                                    if e.pressed_button == Some(MouseButton::Left) {
                                        window.start_window_move();
                                    }
                                }
                            },
                        ))
                    }),
            )
            .child(controls)
            .into_any_element()
    }

    fn render_sidebar(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let store = cx.global::<UiStore>();
        let cfg = store.config.read(cx).snapshot().clone();
        let cat = store.catalog.read(cx).snapshot().clone();
        let active = self.history.current().nav_entry();
        let size = self.sidebar_size();
        let rail = size.is_rail();

        let entry_row = |entry: NavEntry| {
            let is_active = active == Some(entry);
            let icon_color = if is_active {
                theme.palette.primary
            } else {
                theme.palette.muted
            };
            sidebar_row(
                theme,
                rail,
                SharedString::from(format!("nav-{}", entry.id())),
                nav_icon(&cat, entry, 24.0, icon_color),
                self.i18n.t(nav_look(entry).label),
                is_active,
            )
        };

        let mut nav_scroll = div()
            .id("sidebar-nav-scroll")
            .flex_1()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(10.0))
            .px(px(8.0));
        for entry in cfg.workspaces.active().nav_entries() {
            let route = Route::from_nav_entry(entry);
            nav_scroll = nav_scroll.child(entry_row(entry).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.navigate(route.clone(), cx);
                },
            )));
        }

        let settings_btn = entry_row(NavEntry::Settings).on_click(cx.listener(|this, _, _, cx| {
            this.navigate(Route::from_nav_entry(NavEntry::Settings), cx);
        }));

        let footer = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(8.0))
            .border_t_1()
            .border_color(theme.hairline_border())
            .child(settings_btn);

        // The grip overlays the panel's right edge, so the **Rail** stays exactly 64px.
        let dragging = self.sidebar_drag_x.is_some();
        let grip = div()
            .id("sidebar-grip")
            .absolute()
            .top_0()
            .right_0()
            .w(px(5.0))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .border_r_1()
            .border_color(theme.hairline_border())
            .when(dragging, |d| d.bg(theme.palette.primary.to_gpui_rgb()))
            .hover(|s| s.bg(theme.palette.primary.to_gpui_rgb()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if e.click_count == 2 {
                        this.sidebar_drag_x = None;
                        this.set_sidebar(SidebarState::default(), cx);
                    }
                }),
            )
            .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| SidebarResizeGhost));

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w(px(size.width_px()))
            .h_full()
            .bg(theme.bg_deep().to_gpui_rgb())
            .child(nav_scroll)
            .child(footer)
            .child(grip)
            .into_any_element()
    }

    fn render_active_view(
        &mut self,
        content_width_px: f32,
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
        self.requested_icons
            .reconcile(&catalog_state.icon_paths, Instant::now());

        match self.history.current().clone() {
            Route::Setup => {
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
                                action_button(
                                    "setup-prev",
                                    self.i18n.t(MsgKey::ActionBack),
                                    None,
                                    ButtonVariant::Secondary,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.setup_step = this.setup_step.saturating_sub(1);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                action_button(
                                    "setup-next",
                                    if self.setup_step < 3 {
                                        self.i18n.t(MsgKey::ActionNext)
                                    } else {
                                        self.i18n.t(MsgKey::ActionFinish)
                                    },
                                    None,
                                    ButtonVariant::Primary,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if this.setup_step < 3 {
                                            this.setup_step += 1;
                                            cx.notify();
                                        } else {
                                            let mut landing_cfg = cx
                                                .global::<UiStore>()
                                                .config
                                                .read(cx)
                                                .snapshot()
                                                .config
                                                .clone();
                                            landing_cfg.setup_completed = true;
                                            let dest = Route::smart_landing(&landing_cfg);
                                            this.update_config_field(
                                                |c| c.setup_completed = true,
                                                cx,
                                            );
                                            this.navigate(dest, cx);
                                        }
                                    },
                                )),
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
                    .gap(px(4.0))
                    .items_center();
                for (t, lbl) in tabs {
                    bar = bar.child(
                        ghost_tab(format!("world-tab-{lbl}"), lbl, None, t == tab, theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::World { tab: t }, cx);
                            }),
                        ),
                    );
                }
                let refresh_btn = toolbar_button(
                    "world-refresh",
                    self.i18n.t(MsgKey::ActionRefresh),
                    Some(ui_icon(IconName::RefreshCw, 13.0, theme.palette.foreground)),
                    None,
                    false,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, _| {
                    this.app.dispatch(AppCommand::RefreshWorldState);
                }))
                .into_any_element();

                let dailies_search_slot = Self::render_clearable_search_box(
                    &self.dailies_search,
                    "dailies-search-clear",
                    !self.view_states.world.dailies_search_query.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.view_states.world.dailies_search_query.clear();
                        this.dailies_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    },
                    cx,
                );
                let dailies_custom_slot = div()
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(theme.radius_md())
                    .bg(theme.bg_deep().to_gpui_rgb())
                    .border_1()
                    .border_color(theme.palette.border.to_gpui_rgb())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.dailies_custom_input).appearance(false)),
                    )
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
                    .gap(px(10.0))
                    .child(view_header("World State", None, theme))
                    .child(toolbar_row(
                        bar.into_any_element(),
                        Some(refresh_btn),
                        theme,
                    ))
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
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0));
                for (m, lbl) in modes {
                    bar = bar.child(
                        ghost_tab(format!("wiki-mode-{lbl}"), lbl, None, m == mode, theme)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Wiki { mode: m }, cx);
                                let q = this.wiki_search.read(cx).value().to_string();
                                this.trigger_wiki_search(q, cx);
                            })),
                    );
                }
                let search_slot = Self::render_clearable_search_box(
                    &self.wiki_search,
                    "wiki-search-clear",
                    !self.wiki_result.query.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.wiki_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        this.trigger_wiki_search(String::new(), cx);
                    },
                    cx,
                );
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
                    .gap(px(10.0))
                    .child(view_header("Offline Wiki", None, theme))
                    .child(toolbar_row(bar.into_any_element(), None, theme))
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
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0));
                for (c, lbl) in cats {
                    bar = bar.child(
                        ghost_tab(
                            format!("settings-cat-{lbl}"),
                            lbl,
                            None,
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
                    .gap(px(10.0))
                    .child(view_header("Settings", None, theme))
                    .child(toolbar_row(bar.into_any_element(), None, theme));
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
            Route::Dashboard => dashboard::render_dashboard_view(
                &world_state,
                &inv_state,
                &catalog_state,
                &mkt_state,
                &runs_state,
                &cfg_state,
                now_sec,
                theme,
            ),
            Route::Inventory => {
                let search_slot = Self::render_clearable_search_box(
                    &self.inv_search,
                    "inv-search-clear",
                    !self.view_states.inventory.search_query.is_empty(),
                    theme,
                    Self::clear_inventory_search,
                    cx,
                );
                let (inv_el, icons) = inventory::render_inventory_view(
                    &inv_state,
                    &catalog_state,
                    &mkt_state,
                    &self.view_states.inventory,
                    search_slot,
                    content_width_px,
                    theme,
                    &self.i18n,
                    cx,
                );
                if inv_state.holdings.is_empty() {
                    let el = div()
                        .id("inv-empty-scroll")
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(inv_el)
                        .child(Self::render_inventory_source_bar(
                            "inv-view", &cfg_state, &tel_state, theme, cx,
                        ))
                        .into_any_element();
                    (el, icons)
                } else {
                    (inv_el, icons)
                }
            }
            Route::Foundry => {
                let search_slot = Self::render_clearable_search_box(
                    &self.foundry_search,
                    "foundry-search-clear",
                    !self.view_states.foundry.search_query.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.view_states.foundry.search_query.clear();
                        this.view_states
                            .foundry
                            .scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                        this.foundry_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    },
                    cx,
                );
                foundry::render_foundry_view(
                    &inv_state,
                    &catalog_state,
                    &cfg_state,
                    &mut self.view_states.foundry,
                    search_slot,
                    content_width_px,
                    now_sec,
                    theme,
                    &self.i18n,
                    cx,
                )
            }
            Route::Mastery => {
                let search_slot = Self::render_clearable_search_box(
                    &self.mastery_search,
                    "mastery-search-clear",
                    !self.view_states.mastery.search_query.is_empty(),
                    theme,
                    Self::clear_mastery_search,
                    cx,
                );
                mastery::render_mastery_view(
                    &inv_state,
                    &catalog_state,
                    &mkt_state,
                    &world_state,
                    &cfg_state,
                    &mut self.view_states.mastery,
                    search_slot,
                    content_width_px,
                    current_epoch_ms(),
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
                let search_slot = Self::render_clearable_search_box(
                    &self.relics_search,
                    "relics-search-clear",
                    !self.view_states.relics.search_query.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.view_states.relics.search_query.clear();
                        this.view_states
                            .relics
                            .scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                        this.relics_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    },
                    cx,
                );
                (
                    relics::render_relics_view(
                        &inv_state,
                        &catalog_state,
                        &mut self.view_states.relics,
                        search_slot,
                        content_width_px,
                        theme,
                        cx,
                    ),
                    Vec::new(),
                )
            }
            Route::Rivens => {
                let search_slot = Self::render_clearable_search_box(
                    &self.rivens_search,
                    "rivens-search-clear",
                    !self.view_states.rivens.search_query.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.view_states.rivens.search_query.clear();
                        this.view_states
                            .rivens
                            .scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                        this.rivens_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    },
                    cx,
                );
                (
                    rivens::render_rivens_view(
                        &inv_state,
                        &catalog_state,
                        &self.view_states.rivens,
                        search_slot,
                        content_width_px,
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
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0));
                for (t, lbl) in tabs {
                    bar = bar.child(
                        ghost_tab(format!("mkt-tab-{lbl}"), lbl, None, t == tab, theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Market { tab: t }, cx);
                            }),
                        ),
                    );
                }
                let search_slot = Self::render_clearable_search_box(
                    &self.market_search,
                    "market-search-clear",
                    !self.view_states.market_search.is_empty(),
                    theme,
                    |this, window, cx| {
                        this.view_states.market_search.clear();
                        this.view_states
                            .market_browse_scroll
                            .scroll_to_item(0, ScrollStrategy::Top);
                        this.market_search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        cx.notify();
                    },
                    cx,
                );
                let toolbar_right = (tab == MarketTab::Browse)
                    .then(|| div().w(px(260.0)).child(search_slot).into_any_element());
                let (mkt_el, icons) = market::render_market_view(
                    tab,
                    &mkt_state,
                    &inv_state,
                    &catalog_state,
                    &alerts_state,
                    &self.view_states.market_search,
                    &self.view_states.market_browse_scroll,
                    content_width_px,
                    theme,
                    cx,
                );
                let el = div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(view_header("Warframe.Market", None, theme))
                    .child(toolbar_row(bar.into_any_element(), toolbar_right, theme))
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
                let mut bar = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0));
                for (t, lbl) in tabs {
                    bar = bar.child(
                        ghost_tab(format!("stats-tab-{lbl}"), lbl, None, t == tab, theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.navigate(Route::Stats { tab: t }, cx);
                            }),
                        ),
                    );
                }
                let (stats_el, icons) = stats::render_stats_view(
                    tab,
                    &inv_state,
                    &catalog_state,
                    &mkt_state,
                    &runs_state,
                    theme,
                );
                let el = div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(view_header("Stats & Wealth", None, theme))
                    .child(toolbar_row(bar.into_any_element(), None, theme))
                    .child(stats_el)
                    .into_any_element();
                (el, icons)
            }
        }
    }

    fn render_command_palette(&self, theme: &WarMonTheme, cx: &mut Context<Self>) -> AnyElement {
        let cat = cx.global::<UiStore>().catalog.read(cx).snapshot().clone();
        let q = self.palette_query.trim().to_ascii_lowercase();
        let all_routes = [
            (NavEntry::Dashboard, "Command Center / Dashboard"),
            (NavEntry::World, "World State & Timers"),
            (NavEntry::Inventory, "Inventory"),
            (NavEntry::Foundry, "Foundry"),
            (NavEntry::Mastery, "Mastery"),
            (NavEntry::Relics, "Relic Planner & Ducatonator"),
            (NavEntry::Rivens, "Rivens"),
            (NavEntry::Syndicates, "Syndicates"),
            (NavEntry::Market, "Warframe.Market"),
            (NavEntry::MarketAnalysis, "Market Analysis"),
            (NavEntry::Stats, "Stats & Wealth"),
            (NavEntry::Missions, "Missions"),
            (NavEntry::Wiki, "Offline Wiki"),
            (NavEntry::Settings, "Settings"),
        ];

        let mut list = div().flex().flex_col().gap(px(4.0));
        for (entry, name) in all_routes {
            let id = entry.id();
            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) && !id.contains(&q) {
                continue;
            }
            let route = Route::from_nav_entry(entry);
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
                    .rounded(theme.radius_sm())
                    .hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(route.clone(), cx);
                    }))
                    .child(nav_icon(&cat, entry, 16.0, theme.palette.primary))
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
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.command_palette_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(520.0))
                    .max_h(px(460.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .rounded(theme.radius_lg())
                    .overflow_hidden()
                    .bg(theme.palette.surface.to_gpui_rgb())
                    .border_1()
                    .border_color(theme.strong_border())
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().child(Self::render_search_box(
                                &self.palette_search,
                                None,
                                theme,
                            )))
                            .child(
                                icon_button(
                                    "pal-close",
                                    IconName::X,
                                    14.0,
                                    36.0,
                                    theme.palette.muted,
                                    true,
                                    theme,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.command_palette_open = false;
                                        cx.notify();
                                    },
                                )),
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

        let sidebar_w = if is_setup {
            0.0
        } else {
            self.sidebar_size().width_px()
        };
        let owns_scroll = route_owns_scroll(self.history.current());
        let horizontal_chrome = if owns_scroll { 40.0 } else { 48.0 };
        let frame_pad = window_paddings(window);
        let frame_x = f32::from(frame_pad.left + frame_pad.right);
        let content_width_px =
            (f32::from(window.viewport_size().width) - frame_x - sidebar_w - horizontal_chrome)
                .max(320.0);

        let (active_view_el, missing_icons) = self.render_active_view(content_width_px, &theme, cx);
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

        // Virtualized card-list views manage their own bounded `uniform_list` viewport so headers
        // stay pinned and rows load/unload on scroll; other views use a native scrollable container.
        let content = if owns_scroll {
            div()
                .id("main-content-fixed")
                .flex_1()
                .min_w_0()
                .h_full()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .px(px(20.0))
                .pt(px(8.0))
                .pb(px(20.0))
                .child(active_view_el)
        } else {
            div()
                .id("main-content-wrap")
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .id("main-content-scroll")
                        .track_scroll(&self.main_scroll)
                        .size_full()
                        .overflow_y_scroll()
                        .pl(px(20.0))
                        .pr(px(28.0))
                        .pt(px(8.0))
                        .pb(px(20.0))
                        .child(active_view_el),
                )
                .child(vertical_scrollbar(&self.main_scroll, &theme, false))
        };
        body = body.child(content);

        let window_chrome = self.render_window_controls(is_setup, window, &theme, cx);

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.palette.background.to_gpui_rgb())
            .text_color(theme.palette.foreground.to_gpui_rgb())
            .when(
                !window.is_maximized()
                    && matches!(window.window_decorations(), Decorations::Server),
                |d| d.border_1().border_color(theme.hairline_border()),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if (e.keystroke.modifiers.control || e.keystroke.modifiers.platform)
                    && e.keystroke.key == "k"
                {
                    this.command_palette_open = !this.command_palette_open;
                    cx.notify();
                } else if e.keystroke.key == "escape" {
                    if this.command_palette_open {
                        this.command_palette_open = false;
                        cx.notify();
                    } else if this.inspector.is_some() {
                        this.inspector = None;
                        cx.notify();
                    } else if this.notifications_open {
                        this.notifications_open = false;
                        cx.notify();
                    } else if this.has_open_view_popovers() {
                        this.close_view_popovers();
                        cx.notify();
                    }
                }
            }))
            .child(window_chrome)
            .child(body);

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
                            .rounded(theme.radius_sm())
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

            let drawer = div()
                .id("notif-overlay-drawer")
                .w(px(360.0))
                .h_full()
                .flex()
                .flex_col()
                .rounded_l(theme.radius_lg())
                .overflow_hidden()
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_l_1()
                .border_color(theme.strong_border())
                .shadow_lg()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                                    compact_action_button(
                                        "btn-mark-read",
                                        "Mark Read",
                                        None,
                                        ButtonVariant::Secondary,
                                        &theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, _| {
                                            this.app.dispatch(AppCommand::MarkAllNotificationsRead);
                                        },
                                    )),
                                )
                                .child(
                                    compact_action_button(
                                        "btn-quick-snooze",
                                        "Snooze 30m",
                                        None,
                                        ButtonVariant::Secondary,
                                        &theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, _| {
                                            this.app.dispatch(AppCommand::SetQuickSnoozeMinutes(
                                                Some(30),
                                            ));
                                        },
                                    )),
                                )
                                .child(
                                    icon_button(
                                        "btn-close-notifs",
                                        IconName::X,
                                        14.0,
                                        26.0,
                                        theme.palette.muted,
                                        true,
                                        &theme,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.notifications_open = false;
                                            cx.notify();
                                        },
                                    )),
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
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("notif-scroll")
                                .track_scroll(&self.notifications_scroll)
                                .size_full()
                                .overflow_y_scroll()
                                .px(px(14.0))
                                .pr(px(22.0))
                                .pb(px(14.0))
                                .child(list),
                        )
                        .child(vertical_scrollbar(
                            &self.notifications_scroll,
                            &theme,
                            false,
                        )),
                );

            root = root.child(
                div()
                    .id("notif-drawer-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .bg(theme.palette.background.with_alpha(0.45))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.notifications_open = false;
                            cx.notify();
                        }),
                    )
                    .child(drawer),
            );
        }

        let mut inspector_missing_icons = Vec::new();
        if let Some(ref target) = self.inspector {
            let catalog_snap = cx.global::<UiStore>().catalog.read(cx).snapshot().clone();
            let inv_snap = cx.global::<UiStore>().inventory.read(cx).snapshot().clone();
            let modal_title = inspector_modal_title(target);
            let inspector_body = render_inspector_body(
                target,
                &inv_snap,
                &catalog_snap,
                &theme,
                &mut inspector_missing_icons,
                cx,
            );
            let modal = div()
                .id("inspector-modal-dialog")
                .w(px(560.0))
                .max_w(px(640.0))
                .max_h(px(620.0))
                .flex()
                .flex_col()
                .rounded(theme.radius_lg())
                .overflow_hidden()
                .bg(theme.palette.surface.to_gpui_rgb())
                .border_1()
                .border_color(theme.strong_border())
                .shadow_lg()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .px(px(16.0))
                        .py(px(12.0))
                        .bg(theme.bg_deep().to_gpui_rgb())
                        .border_b_1()
                        .border_color(theme.palette.border.to_gpui_rgb())
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme.palette.primary.to_gpui_rgb())
                                .child(modal_title),
                        )
                        .child(
                            icon_button(
                                "btn-close-inspector",
                                IconName::X,
                                14.0,
                                26.0,
                                theme.palette.foreground,
                                true,
                                &theme,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.inspector = None;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("inspector-scroll")
                                .track_scroll(&self.inspector_scroll)
                                .size_full()
                                .overflow_y_scroll()
                                .p(px(16.0))
                                .pr(px(24.0))
                                .child(inspector_body),
                        )
                        .child(vertical_scrollbar(&self.inspector_scroll, &theme, false)),
                );

            root = root.child(
                div()
                    .id("inspector-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.0))
                    .bg(theme.palette.background.with_alpha(0.72))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.inspector = None;
                            cx.notify();
                        }),
                    )
                    .child(modal),
            );
        }
        if !inspector_missing_icons.is_empty() {
            self.enqueue_missing_icons(inspector_missing_icons);
        }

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
                    .rounded(theme.radius_md())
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
                        icon_button(
                            "toast-dismiss",
                            IconName::X,
                            12.0,
                            20.0,
                            theme.palette.muted,
                            false,
                            &theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toast_seq = this.toast_seq.wrapping_add(1);
                            this.last_toast = None;
                            cx.notify();
                        })),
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

/// One **Sidebar** row (a **Nav Entry** or the collapse control), styled like WFHelper:
/// accent fill plus an inset left bar when active. On the **Rail** it shows only the icon.
fn sidebar_row(
    theme: &WarMonTheme,
    rail: bool,
    element_id: SharedString,
    icon: AnyElement,
    label: &str,
    is_active: bool,
) -> gpui::Stateful<gpui::Div> {
    let accent = theme.palette.primary;
    let mut row = div()
        .id(element_id)
        .relative()
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .py(px(10.0))
        .rounded(theme.radius_md())
        .when(rail, Styled::justify_center)
        .when(!rail, |d| d.gap(px(12.0)).px(px(14.0)))
        .when(is_active, |d| d.bg(accent.with_alpha(0.15)))
        .when(!is_active, |d| {
            d.hover(|s| s.bg(theme.bg_hover().to_gpui_rgb()))
        })
        .child(icon);
    if is_active {
        row = row.child(
            div()
                .absolute()
                .left_0()
                .top(px(6.0))
                .bottom(px(6.0))
                .w(px(4.0))
                .rounded_r(theme.radius_xs())
                .bg(accent.to_gpui_rgb()),
        );
    }
    if !rail {
        row = row.child(
            div()
                .text_base()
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
                .child(label.to_owned()),
        );
    }
    row
}

/// Views that host a virtualized `uniform_list` manage their own vertical scroll viewport so
/// `uniform_list` receives a bounded height and loads/unloads rows strictly on scroll.
pub fn route_owns_scroll(route: &Route) -> bool {
    matches!(
        route,
        Route::Inventory
            | Route::Foundry
            | Route::Mastery
            | Route::Relics
            | Route::Rivens
            | Route::Market {
                tab: MarketTab::Browse
            }
    )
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

    #[test]
    fn icon_request_tracker_retries_after_eviction_and_failure_cooldown() {
        let mut tracker = IconRequestTracker::new(Duration::from_secs(30));
        let t0 = Instant::now();

        // First request dispatches and suppresses immediate duplicates while in flight.
        assert_eq!(
            tracker.take_batch(vec!["foo".into(), "bar".into()], t0, 10),
            vec!["foo".to_owned(), "bar".to_owned()]
        );
        assert_eq!(
            tracker.take_batch(
                vec!["foo".into(), "bar".into()],
                t0 + Duration::from_secs(1),
                10
            ),
            Vec::<String>::new()
        );

        // Once `"foo"` arrives in `icon_paths`, reconcile clears it from in_flight.
        let mut present = HashMap::new();
        present.insert("foo".to_owned(), PathBuf::from("/tmp/foo.png"));
        tracker.reconcile(&present, t0 + Duration::from_secs(2));

        // If `"foo"` is subsequently evicted from `icon_paths`, it can be re-requested immediately
        // without waiting for `catalog_state.item_count` to change.
        present.clear();
        tracker.reconcile(&present, t0 + Duration::from_secs(3));
        assert_eq!(
            tracker.take_batch(
                vec!["foo".into(), "bar".into()],
                t0 + Duration::from_secs(3),
                10
            ),
            vec!["foo".to_owned()],
            "evicted key must re-request immediately while failed key stays in cooldown"
        );

        // Once the retry cooldown expires, transiently failed `"bar"` is eligible for retry.
        tracker.reconcile(&present, t0 + Duration::from_secs(31));
        assert_eq!(
            tracker.take_batch(vec!["bar".into()], t0 + Duration::from_secs(31), 10),
            vec!["bar".to_owned()]
        );
    }

    #[test]
    fn next_pending_completion_delay_picks_earliest_future_recipe() {
        let recipes = vec![
            warmon_domain::PendingRecipe {
                item_oid: "oid-a".into(),
                internal_path: warmon_domain::InternalPath::normalize("/Lotus/A").expect("path"),
                completion_at_ms: 900,
            },
            warmon_domain::PendingRecipe {
                item_oid: "oid-b".into(),
                internal_path: warmon_domain::InternalPath::normalize("/Lotus/B").expect("path"),
                completion_at_ms: 5_000,
            },
            warmon_domain::PendingRecipe {
                item_oid: "oid-c".into(),
                internal_path: warmon_domain::InternalPath::normalize("/Lotus/C").expect("path"),
                completion_at_ms: 2_500,
            },
        ];
        assert_eq!(
            next_pending_completion_delay(&recipes, 1_000),
            Some((2_500, Duration::from_millis(1_600)))
        );
        assert_eq!(next_pending_completion_delay(&recipes, 5_000), None);

        // Fractional-second completion regression: a recipe completing at `10_500 ms` wakes at
        // `10_600 ms`, where millisecond-precise `count_ready_pending_recipes` marks it ready
        // (`1`) and the scheduler returns `None` instead of leaving it stuck pending.
        let frac = vec![warmon_domain::PendingRecipe {
            item_oid: "oid-frac".into(),
            internal_path: warmon_domain::InternalPath::normalize("/Lotus/Frac").expect("path"),
            completion_at_ms: 10_500,
        }];
        let (target_ms, delay) = next_pending_completion_delay(&frac, 10_000).expect("scheduled");
        assert_eq!(target_ms, 10_500);
        let wakeup_ms = 10_000 + delay.as_millis() as i64;
        assert_eq!(wakeup_ms, 10_600);
        assert_eq!(mastery::count_ready_pending_recipes(&frac, 10_000), 0);
        assert_eq!(mastery::count_ready_pending_recipes(&frac, wakeup_ms), 1);
        assert_eq!(next_pending_completion_delay(&frac, wakeup_ms), None);
    }
}
