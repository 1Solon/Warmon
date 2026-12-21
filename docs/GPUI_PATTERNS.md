# WarMon GPUI 0.3 & `gpui-kit` Patterns

Verified idioms for `gpui 0.3.0` and the git-pinned `gpui-kit` used by `warmon-ui`. Consult this before digging into `.cargo/registry` or `.cargo/git/checkouts`.

## 1. Responsive CSS Grid Rows

- `div().w_full().grid().grid_cols(cols).gap(px(8.0))` expands cards edge-to-edge with `1fr` tracks.
- For a partial final row, pass `row_cols = slice.len() as u16` so cards expand across the row instead of leaving trailing blank cells.
- Derive column count from `content_width_px` (computed in `ShellRoot::render` from `window.viewport_size().width`).

## 2. Virtualized Scrolling (`uniform_list`) & Scrollbars

- Wrap every card-list `uniform_list` with `components::virtual_scroll_viewport(list, &scroll_handle, &sb_theme, square)`.
- `uniform_list` **requires a bounded height**: its parent chain must carry `flex_1().min_h_0().overflow_hidden()`, and the route must be listed in `shell::route_owns_scroll` so the shell does not wrap it in an outer `overflow_y_scroll()`.
- Every `uniform_list` row must have identical height (constant card height + bottom padding).
- `components::vertical_scrollbar(handle, theme, square)` wraps `gpui_kit::component::scroll::Scrollbar::vertical` with `ScrollbarMode::Always`; the handle must implement `ScrollbarHandle + Clone` (`ScrollHandle` and `UniformListScrollHandle` both do).
- When `cx.processor(move |...|)` captures `theme`, clone a `let sb_theme = theme.clone();` beforehand for `virtual_scroll_viewport`.

## 3. Floating Popovers & Modals (Zero Layout Shift)

- **Button-anchored popovers / dropdowns** (`Filters`, `Sort`):
  1. Wrap the trigger button in `div().relative()`.
  2. When open, attach a zero-size bottom-right anchor (`div().absolute().top_full().right_0().mt(px(4.0))`) containing:
     ```rust
     deferred(
         anchored()
             .anchor(Anchor::TopRight)
             .snap_to_window_with_margin(px(12.0))
             .child(popover_panel),
     )
     .priority(20)
     ```
  3. Put `.occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())` on `popover_panel`.
  4. Put a transparent `.absolute().inset_0().occlude()` backdrop at the end of the view's `.relative()` root (`priority 0 < 20`) to close the popover on any outside click without activating cards behind it or double-toggling the trigger button.
- **Centered modals & overlay drawers** (`Inspector`, `Notifications`, `Command Palette`):
  - Render on `ShellRoot`'s `.relative()` root as `.absolute().inset_0().occlude()` with a dimmed backdrop closing on `MouseButton::Left` and `stop_propagation()` on the dialog container. Never push/shrink the main content flex row.

## 4. Custom Borderless Window Chrome (Windows)

- `WindowOptions::titlebar`: pass `Some(TitlebarOptions { title: Some("WarMon".into()), appears_transparent: true, traffic_light_position: None })` in `crates/warmon-ui/src/lib.rs` to hide the native OS titlebar while keeping native DWM shadows, resize borders, Aero Snap, and Windows 11 Snap Layouts.
- Drag regions: `.window_control_area(WindowControlArea::Drag)`. Keep clickable buttons (Collapse, Back, Forward) as siblings—never children—of a drag region.
- Window controls (`IconName::WindowMinimize`, `WindowMaximize`, `WindowRestore`, `WindowClose`):
  - On Windows (`cfg!(target_os = "windows")`), attach **only** `.window_control_area(WindowControlArea::{Min, Max, Close})` with **no** `on_click` handler (GPUI's `handle_nc_mouse_up_msg` suppresses native minimize/maximize/close if an app handler consumes the event).
  - On non-Windows, attach `.on_click` calling `window.minimize_window()`, `window.zoom_window()`, or `window.remove_window()`.

## 5. Visual Language & Styling Gotchas

- **Reference view**: Match `crates/warmon-ui/src/views/inventory.rs` for new or redesigned views—single-line `text_2xl` title + calm right-hand stats, one `36px` primary toolbar (borderless ghost tabs, square `36px` search box, `Filters`/`Sort` popovers), `1px` quiet hairline borders, recessed `bg_deep` artwork bays, restrained monochrome + `palette.primary` gold palette, and crisp icons (`ui_icon` / `game_icon`) instead of raw Unicode symbols (`⚠`, `★`, `☆`, `▾`).
- **Single `border_color` per element**: GPUI 0.3 stores one `border_color` for all four sides. Calling `.border_1().border_color(hairline).border_l_4().border_color(accent)` paints all four borders `accent`; if a single-edge stripe is needed, render it as a sibling `div().w(px(3.0)).flex_shrink_0().bg(...)` inside a `flex_row().items_stretch().overflow_hidden()` container.

## 6. SVG Icons (No Raw `gpui::svg()`)

- Raw `gpui::svg()` defaults to **transparent** if `.text_color(...)` is not set directly on the SVG element. `cargo xtask check-deps` forbids direct `svg()` calls outside `crates/warmon-ui/src/components.rs`.
- Use one of:
  - `components::ui_icon(IconName::..., size, color)` for fixed-color Lucide icons,
  - `components::tinted_svg("nav/foo.svg", size, color)` for embedded monochrome SVGs, or
  - `.text_size(px(size)).text_color(...).hover(|s| s.text_color(...)).child(IconName::...)` (`IconName`'s `RenderOnce` reads `window.text_style().color` so hover color transitions work automatically).
- For Warframe game artwork, use `components::game_icon(catalog, key, fallback, size, color)` backed by `OFFICIAL_WARFRAME_UI_ICONS` or bundled `crates/warmon-ui/assets/nav/` assets.

## 7. Visual Verification

- Capture the running WarMon window with `cargo xtask screenshot` (writes `.cache/screenshots/warmon.png`), or pass `--launch --route <route>` to build into isolated `target/xtask` and launch a disposable `--data-dir` snapshot of `%LOCALAPPDATA%\WarMon` alongside a running `cargo dev`. Inspect captures with `read_file`.
