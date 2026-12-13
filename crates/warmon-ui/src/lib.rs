//! WarMon GPUI desktop shell, 17 views, 6 overlay roles, theming, Fluent i18n, and CLI dispatch.

pub mod cli;
pub mod components;
pub mod i18n;
pub mod image_cache;
pub mod overlays;
pub mod platform_window;
pub mod router;
pub mod shell;
pub mod store;
pub mod theme;
pub mod views;

use std::sync::Arc;

use gpui::{App, AppContext, Bounds, QuitMode, WindowBounds, WindowOptions, px, size};
use warmon_app::AppHandle;

use crate::shell::ShellRoot;
use crate::store::UiStore;
use crate::theme::WarMonTheme;

/// Launch the GPUI desktop application with `QuitMode::Explicit`, `UiStore`, and `WarMonTheme`.
pub fn run_gui(app_handle: Arc<AppHandle>) {
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        cx.set_quit_mode(QuitMode::Explicit);

        let store = UiStore::init(&app_handle, cx);
        let preset_id = store.config.read(cx).snapshot().config.theme_preset.clone();
        cx.set_global(WarMonTheme::preset(&preset_id));

        let bounds = Bounds::centered(None, size(px(1200.0), px(780.0)), cx);
        let handle = Arc::clone(&app_handle);
        let shutdown_handle = Arc::clone(&app_handle);

        cx.on_window_closed(move |cx, _window_id| {
            if cx.windows().is_empty() {
                let close_to_tray = cx
                    .try_global::<UiStore>()
                    .is_some_and(|s| s.config.read(cx).snapshot().config.close_to_tray);
                if !close_to_tray {
                    shutdown_handle.dispatch(warmon_app::AppCommand::Shutdown);
                    cx.quit();
                }
            }
        })
        .detach();

        // In `gpui 0.3.0`, `App::open_window` returns an async `Task` whose drop cancels
        // window creation; always await it inside a detached foreground task.
        let open_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("WarMon");
                cx.new(|cx| ShellRoot::new(handle, cx))
            },
        );
        cx.spawn(async move |cx| match open_task.await {
            Ok(_) => {
                cx.update(|cx| cx.activate(true));
            }
            Err(err) => {
                tracing::error!(?err, "failed to open WarMon main window");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}
