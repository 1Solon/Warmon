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

## 4. Custom Borderless Window Chrome (Windows & Linux)

- `WindowOptions::titlebar` + `WindowOptions::window_decorations`: pass `Some(TitlebarOptions { title: Some("WarMon".into()), appears_transparent: true, traffic_light_position: None })` and `window_decorations: Some(WindowDecorations::Client)` in `crates/warmon-ui/src/lib.rs`. On Windows, `appears_transparent` hides the native titlebar while keeping native DWM shadows, resize borders, Aero Snap, and Windows 11 Snap Layouts. On Linux (Wayland & X11), `WindowDecorations::Client` hides native server-side decorations while `gpui_kit::component::Root`'s built-in `window_border()` provides client-side resize handles, tiling-aware shadows, and the outer hairline frame (`window_radius = 0px`, `window_border = theme.hairline_border()` synced in `WarMonTheme::sync_gpui_kit`).
- Drag regions: `.window_control_area(WindowControlArea::Drag)` on Windows, plus armed left-drag `window.start_window_move()` (and double-click `window.titlebar_double_click()`) on non-Windows since `gpui_platform_linux` does not handle hit-test drag regions natively. Keep clickable buttons (Collapse, Back, Forward) as siblings—never children—of a drag region.
- Window controls (`IconName::WindowMinimize`, `WindowMaximize`, `WindowRestore`, `WindowClose`):
  - On Windows (`cfg!(target_os = "windows")`), attach **only** `.window_control_area(WindowControlArea::{Min, Max, Close})` with **no** `on_click` handler (GPUI's `handle_nc_mouse_up_msg` suppresses native minimize/maximize/close if an app handler consumes the event).
  - On non-Windows, attach `.on_click` calling `window.minimize_window()`, `window.zoom_window()`, or `window.remove_window()`.
- **App icon (Windows)**: `gpui_platform_windows` automatically loads Win32 icon resource ID `1` into `WNDCLASSW.hIcon`. Keep `crates/warmon-ui/assets/warmon.rc` (`1 ICON "warmon.ico"`, compiled by `embed-resource` in `build.rs`) and `warmon.ico` (8-bit 32bpp RGBA PNG frames generated from `assets/app_icon.svg`, validated by `assets::tests::windows_app_icon_rc_and_ico_layers_are_valid_8bit_rgba`).

## 5. Visual Language, Reusable Primitives & Styling Gotchas

- **Top-level directive**: Every view and shell overlay MUST compose from the shared Orokin primitives in `crates/warmon-ui/src/primitives.rs` (re-exported via `crates/warmon-ui/src/components.rs`) and `WarMonTheme` color/radius tokens (`theme.rs`)—never hand-roll bespoke headers, tabs, buttons, popovers, search inputs, tags, or hardcoded `HexColor(...)` / `rgb(...)` / `.rounded*(px(<n>))` literals (enforced by `cargo xtask check-deps`).
- **Canonical primitive catalog (`primitives.rs` / `components.rs`)**:
  - **Headers**: `view_header(title, right_slot, theme)`, `header_stats_row()`, `header_stat(icon, label, value, value_color, theme)`.
  - **Toolbars & controls**: `toolbar_row(left, right, theme)` (`36px` row + `hairline_border()` bottom divider), `ghost_tab(id, label, icon, active, theme)` (`h(36)` borderless tab), `toolbar_button(id, label, leading, trailing, active, theme)`, `filter_chip(id, label, icon, active, theme)` (`h(28)`), `action_button` (`h(32)`), `compact_action_button` (`h(24)`), `icon_button`, and `ShellRoot::render_search_box` / `render_clearable_search_box` (`h(36)` `bg_deep`).
  - **Popovers**: `anchored_popover(id, width_px, content, theme)`, `popover_header(title, right_slot, theme)`, `popover_check_row`, `popover_option_row`, `dismiss_backdrop(id)`.
  - **Surfaces & data display**: `section_panel`, `section_card`, `surface_card`, `recessed_tile`, `kpi_card` / `kpi_card_with_icon`, `artwork_bay`, `item_artwork`, `resolve_item_icon`, `subtle_tag` (and `status_pill` / `pill_badge`), `currency_readout`, `progress_bar`, `table_row_shell`, `toggle_row`, `empty_state` / `empty_state_panel`, `responsive_grid_columns`, and `virtual_scroll_viewport(..., false)`.
- **Restraint & iconography**: Use `theme.radius_*()` tokens (`RADIUS_PIP`..`RADIUS_LG` in `theme.rs`) with `1px` `hairline_border()` and recessed `bg_deep` artwork bays; keep chrome restrained monochrome + `palette.primary` gold (semantic colors for status/currency/rarity only), and use `ui_icon` / `game_icon` instead of raw Unicode symbols (`⚠`, `★`, `☆`, `▾`, `→`, `↑`, `↓`).
- **Single `border_color` per element**: GPUI 0.3 stores one `border_color` for all four sides. Calling `.border_1().border_color(hairline).border_l_4().border_color(accent)` paints all four borders `accent`; if a single-edge stripe is needed, render it as a sibling `div().w(px(3.0)).flex_shrink_0().bg(...)` inside a `flex_row().items_stretch().overflow_hidden()` container.

## 6. SVG Icons (No Raw `gpui::svg()`)

- Raw `gpui::svg()` defaults to **transparent** if `.text_color(...)` is not set directly on the SVG element. `cargo xtask check-deps` forbids direct `svg()` calls outside `crates/warmon-ui/src/components.rs`.
- Use one of:
  - `components::ui_icon(IconName::..., size, color)` for fixed-color Lucide icons,
  - `components::tinted_svg("nav/foo.svg", size, color)` (or `components::tinted_svg_sized(path, w, h, color)` for non-square glyphs) for embedded monochrome SVGs, or
  - `.text_size(px(size)).text_color(...).hover(|s| s.text_color(...)).child(IconName::...)` (`IconName`'s `RenderOnce` reads `window.text_style().color` so hover color transitions work automatically).
- For Warframe game artwork, use `components::game_icon(catalog, key, fallback, size, color)` backed by `OFFICIAL_WARFRAME_UI_ICONS` or bundled `crates/warmon-ui/assets/nav/` assets.
- For catalog item icons (`InternalPath`), always go through `components::item_artwork(..., &mut missing_icons)` or `components::resolve_item_icon(catalog, path, &mut missing_icons)` and forward `missing_icons` to `ShellRoot::enqueue_missing_icons` (either via `(AnyElement, Vec<String>)` returned to `ShellRoot::render` or inside `uniform_list`'s processor closure). Direct `catalog.local_icon_for(...)` calls outside `components.rs` are rejected by `cargo xtask check-deps`.

## 7. Visual Verification

- Capture the running WarMon window with `cargo xtask screenshot` (writes `.cache/screenshots/warmon.png`), or pass `--launch --route <route>` to build into isolated `target/xtask` and launch a disposable `--data-dir` snapshot of `%LOCALAPPDATA%\WarMon` alongside a running `cargo dev`. Pass `--crop WxH+X+Y --zoom N` (e.g. `--crop 320x64+0+0 --zoom 4`) for nearest-neighbor close-ups when checking `<= 16px` icon or baseline alignment. Inspect captures with `read_file`.

## 8. Window Bounds & Multi-Monitor Restore (`window_bounds.rs`)

- **Always pass matching `WindowOptions::display_id` alongside `window_bounds`**: On Windows, `gpui_platform_windows`'s `retrieve_window_placement` runs `display.check_given_bounds(initial_bounds)` against `display_id` (defaulting to the primary monitor) and silently discards `window_bounds` if the rect's center sits on a different monitor.
- **Disambiguate mixed-DPI monitors via `display.uuid()`**: `WindowsDisplay::new` divides each monitor's origin by that monitor's own scale factor, so adjacent monitors with different DPI scales can overlap in GPUI logical pixels. Persist `display.uuid()` alongside `[x, y, width, height]` and match UUID first before falling back to center-point / overlap / primary display (implemented in `crates/warmon-ui/src/window_bounds.rs`).
- **Avoid top-taskbar drift**: Win32 `GetWindowPlacement` / `SetWindowPlacement` use workspace coordinates (`y = 0` sits right below a top taskbar). Clamp `y` against `display.bounds().top` (not `visible_bounds().top`), while using `visible_bounds().bottom` to keep the titlebar above a bottom taskbar.
- **Persist during session + on both close paths**: Observe both `cx.observe_window_bounds(window, ...)` and `cx.observe_window_display(window, ...)`, debouncing writes via `cx.spawn_in(window, ...)` (so `cargo dev` killing the child process still preserves the latest position). Flush immediately in `window.on_window_should_close` **and** before any explicit `window.remove_window()` call (which bypasses `on_window_should_close`).
