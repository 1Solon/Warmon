//! WarMon GPUI desktop shell, 17 views, 6 overlay roles, theming, Fluent i18n, and CLI dispatch.

pub mod assets;
pub mod cli;
pub mod components;
pub mod i18n;
pub mod image_cache;
pub mod kim_overlay;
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
pub mod window_bounds;

use std::sync::Arc;

use gpui::{App, AppContext, QuitMode, TitlebarOptions, WindowDecorations, WindowOptions};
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
            let kim_overlay_ctrl = crate::kim_overlay::install_kim_overlay_controller(&store, cx);
            let initial_cfg = store.config.read(cx).snapshot().config.clone();
            let preset_id = initial_cfg.theme_preset.clone();
            let theme = WarMonTheme::preset(&preset_id);
            theme.sync_gpui_kit(cx);
            cx.set_global(theme);
            cx.set_global(crate::i18n::I18n::new(initial_cfg.ui_locale.clone()));

            let (window_bounds, display_id) =
                crate::window_bounds::resolve_initial_window_options(&initial_cfg, cx);
            let handle = Arc::clone(&app_handle);
            let shutdown_handle = Arc::clone(&app_handle);
            let boot_route = initial_route.clone();
            let main_window_id: std::rc::Rc<std::cell::Cell<Option<gpui::WindowId>>> =
                std::rc::Rc::new(std::cell::Cell::new(None));
            let main_window_id_close = std::rc::Rc::clone(&main_window_id);
            let kim_ctrl_close = kim_overlay_ctrl.clone();
            let shutting_down: std::rc::Rc<std::cell::Cell<bool>> =
                std::rc::Rc::new(std::cell::Cell::new(false));

            cx.on_window_closed(move |cx, window_id| {
                let closed_main = main_window_id_close.get() == Some(window_id);
                let should_quit = if closed_main || cx.windows().is_empty() {
                    !cx.try_global::<UiStore>()
                        .is_some_and(|s| s.config.read(cx).snapshot().config.close_to_tray)
                } else {
                    false
                };
                if should_quit && !shutting_down.replace(true) {
                    kim_ctrl_close.close_if_open(cx);
                    let handle = Arc::clone(&shutdown_handle);
                    cx.spawn(async move |cx| {
                        let rx = handle.flush_config_async(std::time::Duration::from_secs(2));
                        match rx.recv().await {
                            Ok(Ok(())) => {}
                            Ok(Err(err)) => {
                                tracing::warn!(
                                    error = %err,
                                    "configuration flush failed during shutdown"
                                );
                            }
                            Err(_) => {
                                tracing::warn!(
                                    "configuration flush channel closed during shutdown"
                                );
                            }
                        }
                        handle.dispatch(warmon_app::AppCommand::Shutdown);
                        cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
            })
            .detach();

            // Use `gpui_kit::open_window` so `ShellRoot` is wrapped in `gpui_kit::component::Root`
            // (enabling native inputs, popovers, sheets, and tooltips) and await the async task.
            let open_task = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    display_id,
                    titlebar: Some(TitlebarOptions {
                        title: Some("WarMon".into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    window_decorations: Some(WindowDecorations::Client),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WarMon");
                    cx.new(|cx| ShellRoot::new(handle, boot_route, window, cx))
                },
            );
            cx.spawn(async move |cx| match open_task.await {
                Ok(win) => {
                    main_window_id.set(Some(win.0.window_id()));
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
