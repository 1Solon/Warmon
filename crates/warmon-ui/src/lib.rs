//! WarMon GPUI desktop shell, 17 views, 6 overlay roles, theming, Fluent i18n, and CLI dispatch.

pub mod assets;
pub mod cli;
pub mod components;
pub mod i18n;
pub mod image_cache;
pub mod logging;
pub mod nav;
pub mod overlays;
pub mod platform_window;
pub mod primitives;
pub mod router;
pub mod shell;
pub mod store;
pub mod theme;
pub mod views;

use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use warmon_app::AppHandle;

use crate::router::Route;
use crate::shell::ShellRoot;
use crate::store::UiStore;
use crate::theme::WarMonTheme;

/// Launch the GPUI desktop application with `QuitMode::Explicit`, `UiStore`, and `WarMonTheme`.
pub fn run_gui(app_handle: Arc<AppHandle>) {
    run_gui_with_route(app_handle, None);
}

/// Launch the GPUI desktop application optionally opening directly to `initial_route`.
pub fn run_gui_with_route(app_handle: Arc<AppHandle>, initial_route: Option<Route>) {
    gpui_platform::application()
        .with_assets(crate::assets::WarMonAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            cx.set_quit_mode(QuitMode::Explicit);

            let store = UiStore::init(&app_handle, cx);
            let preset_id = store.config.read(cx).snapshot().config.theme_preset.clone();
            let theme = WarMonTheme::preset(&preset_id);
            theme.sync_gpui_kit(cx);
            cx.set_global(theme);

            let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
            let handle = Arc::clone(&app_handle);
            let shutdown_handle = Arc::clone(&app_handle);
            let boot_route = initial_route.clone();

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

            // Use `gpui_kit::open_window` so `ShellRoot` is wrapped in `gpui_kit::component::Root`
            // (enabling native inputs, popovers, sheets, and tooltips) and await the async task.
            let open_task = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("WarMon".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WarMon");
                    cx.new(|cx| ShellRoot::new(handle, boot_route, window, cx))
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
