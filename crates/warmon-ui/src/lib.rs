//! WarMon GPUI desktop shell, 17 views, 6 overlay roles, theming, Fluent i18n, and CLI dispatch.

pub mod cli;
pub mod platform_window;

use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Context, IntoElement, ParentElement, QuitMode, Render, Styled, Window,
    WindowBounds, WindowOptions, div, px, rgb, size,
};
use warmon_app::{AppEvent, AppHandle};

/// Minimal M0.1 shell view (replaced by full 17-view reactive shell in M1.3).
pub struct ShellRoot {
    safe_mode: bool,
    last_event: String,
    _app: Arc<AppHandle>,
}

impl ShellRoot {
    pub fn new(app: Arc<AppHandle>, cx: &mut Context<Self>) -> Self {
        let safe_mode = app.status_watch().borrow().safe_mode;
        let events = app.events();

        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let should_focus = matches!(event, AppEvent::FocusMainWindow);
                let label = format!("{event:?}");
                let _ = this.update(cx, |view, cx| {
                    view.last_event = label;
                    cx.notify();
                });
                if should_focus {
                    cx.update(|cx| {
                        cx.activate(true);
                    });
                }
            }
        })
        .detach();

        Self {
            safe_mode,
            last_event: "Ready".to_owned(),
            _app: app,
        }
    }
}

impl Render for ShellRoot {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mode_badge = if self.safe_mode {
            "WarMon — Safe Mode"
        } else {
            "WarMon"
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .bg(rgb(0x000F_1117))
            .text_color(rgb(0x00EC_EFF4))
            .child(div().text_xl().child(mode_badge))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0x009A_A3B2))
                    .child(format!("Status: {}", self.last_event)),
            )
    }
}

/// Launch the GPUI desktop application with `QuitMode::Explicit`.
pub fn run_gui(app_handle: Arc<AppHandle>) {
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        cx.set_quit_mode(QuitMode::Explicit);

        let bounds = Bounds::centered(None, size(px(1100.0), px(720.0)), cx);
        let handle = Arc::clone(&app_handle);

        drop(cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("WarMon");
                cx.new(|cx| ShellRoot::new(handle, cx))
            },
        ));
        cx.activate(true);
    });
}
