# Live Overlay Orchestration, Apache-2.0 OCR Engine & Platform Capture

Architectural rationale is permanently recorded in [ADR-0005: Pure `OverlayOrchestrator`, Structured GPUI Layout, and Tiered Linux Fallback](../adr/0005-overlay-orchestrator-structured-layout-and-tiered-fallback.md). All Win32 GPUI overlay hooks and Apache-2.0 ONNX + WinRT OCR invariants below were verified live against `2560x1440` borderless-fullscreen Warframe on Windows.

## 1. Window Topology, GPUI Setup & Lifecycle (`warmon-ui`)

- **Six distinct `Overlay Role` windows:** `RelicRewards`, `RelicPlanner`, `RivenLeft`, `RivenRight`, `TradeNotification`, and `KimGuide` (which replaced the retired `ArbiSummary` overlay role). Keeping `RivenLeft` and `RivenRight` as two independent side-by-side windows leaves the center Warframe Riven card unobstructed and lets `RivenRight` transiently hide during bottom-right `"FITS IN"` weapon-plate OCR.
- **Lazy creation, kept warm while Warframe runs:** Each overlay window is created lazily on its first show (or Settings live Test Trigger), then kept alive and toggled via non-focus-stealing visibility calls (`ShowWindow(SW_SHOWNA)`/`SW_HIDE` + `SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE)` on Windows; surface hide/reopen on Wayland `LayerShell`; unmap/map on X11) to prevent DWM `WS_EX_LAYERED` flashes and GPUI close/recreate GPU churn. All overlay windows are cleanly destroyed on `GameSessionEnded` or explicit shutdown to reclaim GPU memory.
- **Focus-loss auto-hide:** Whenever Warframe is minimized or loses foreground focus to another app, active overlays automatically hide and re-appear if still active on refocus — **except** while in `Interactive Unlock` mode, during Settings Placement / Test Trigger previews, or for `KimGuide` (which stays visible until the conversation finishes, auto-hides, or is dismissed).
- **Verified Standalone GPUI `0.3.0` + Win32 Overlay Invariants (`warmon-ui::platform_window`):**
  - `gpui_platform::application().with_quit_mode(QuitMode::Explicit)`.
  - `WindowOptions`: `kind: WindowKind::PopUp`, `titlebar: None`, `focus: false`, `show: true`, `is_movable: true`, `is_resizable: false`, `is_minimizable: false`, `window_background: WindowBackgroundAppearance::Transparent`, `inactive_frame_interval: None`.
  - Extract raw `HWND` via `raw_window_handle::HasWindowHandle::window_handle(window)` → `RawWindowHandle::Win32(h)`.
  - Apply `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` (+ `WS_EX_TRANSPARENT` when locked; clear `WS_EX_APPWINDOW`) via `SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next)` + `SetWindowPos(..., SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED)`.
  - **Hard invariant:** Always preserve `WS_EX_NOREDIRECTIONBITMAP` and `WS_EX_LAYERED` continuously; **never** call `UpdateLayeredWindow` or `SetLayeredWindowAttributes` (DirectComposition owns the premultiplied alpha surface). Toggle only `WS_EX_TRANSPARENT` + `WS_EX_NOACTIVATE` for click-through vs. interactive mode.
  - Dragging uses GPUI's `window.start_window_move()` (with Win32 `ReleaseCapture` + `SendMessageW(WM_NCLBUTTONDOWN, HTCAPTION)` fallback).

## 2. Pure `OverlayOrchestrator` State Machine & Concurrency (`warmon-domain` / `warmon-app`)

- **Single pure, clock- and deadline-driven reducer in `warmon-domain`:** Mirrors `TelemetryReducer` ([ADR-0002](../adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md)). Owned by `warmon-app`, it consumes `GameEvent`s, hotkey triggers, OCR/price-enrichment results, bounds updates, and `Tick { now_ms }`, returning `OverlayEffect`s (schedule capture/OCR, hide-before-capture, fetch WFM auctions/prices, submit `+rep`, open URL/main view), `Arc<OverlaySnapshot>` updates, and `next_deadline_ms`.
- **Generation-token cancellation & modal exclusivity:** Every scan/session increments a monotonic generation token so superseded or closed-screen OCR completions are discarded cleanly. `RelicRewards`, `RelicPlanner`, and `RivenSession` (`RivenLeft` + `RivenRight`) are mutually exclusive modal game screens (opening a newer screen cancels/hides the previous one), while `KimGuide` and `TradeNotification` operate independently and may coexist alongside any modal overlay.
- **Hide-before-capture handshake:** Before `warmon-app` invokes `ScreenCapturer`, any visible overlay whose current screen rect intersects the requested capture region is hidden and acknowledged by `warmon-ui` (with a tight timeout bound) before the frame is grabbed, preventing OCR from ever self-reading WarMon's own HUD.

## 3. Per-Role Trigger, Sync & Dismissal Specs

1. **`RelicRewards` (Auto + `F8`):**
   - Auto-trigger (`RelicRewardScreenOpened`): `650 ms` delay measured from `observed_at - staleness_ms`; up to 10 attempts over a `5 s` retry window (`450 ms` interval); early exit after 3 consecutive `layoutCount == 0` misses; `+1` partial-layout retry; suppress display if final matched count disagrees with card-bar count (`countedCards > 0 && itemCount != countedCards`).
   - Auto-hide: `14.5 s` normal / `10 s` Omnia fissure, `5 s` minimum visible floor, shortened to `1.5 s` grace on `RelicRewardScreenClosed`.
   - Manual `F8` trigger bypasses stale/cooldown gates and shows a `3 s` transient status pill (`"Scanning..."` / `"No relic rewards detected"`) on miss.
   - Renders cached prices + ownership/mastery/Foundry/vaulted/set-part badges immediately after OCR (`~130–150 ms`), with a `4 s` Best-Pick settle cap if async WFM refreshes complete after first paint.
   - Opt-in `ocr_debug_images_enabled` (default `false`) writes **ROI-only crops** + OCR JSON to `<data_dir>/debug/ocr/` in a 20-capture ring buffer with automatic purge on disable (see [07-import-export-and-privacy.md](./07-import-export-and-privacy.md)).
2. **`RelicPlanner` (Auto + optional hotkey):**
   - Auto-opens on `RelicPickerOpened`, auto-closes on `RelicPickerClosed` or `120 s` idle (`4.5 s` on error).
   - Era resolution: prefers authoritative `ActiveFissureTagChanged` (`VOIDT1..T6`, cached `25 min` across endless rounds, cleared on `MissionEnded`) with a `labelOnly` sanity OCR check (catching Omnia pickers that open Lith-first); falls back to priority OCR (`filter tab` → `row tiles` → `header bands`) with self-read rejection against WarMon's displayed recommendation rows.
   - Filter synchronization uses an explicit **"Push to Overlay"** action in `Relics` view (showing an active-preset badge) rather than live-mirroring desktop browsing.
3. **`RivenLeft` & `RivenRight` (Auto + `F6`):**
   - Driven by `RivenSessionEvent`:
     - `Opened` / `ChatLinkOpened`: `200 ms` delay → UI Ready Gate (`40 ms` poll up to `1800 ms`, 3 stable frames) → single-card scan (`en_PP-OCRv3_det` + `en_PP-OCRv4_mobile_rec`, retry `650 ms` if `<2` stats).
     - `RollConfirmed`: `2850 ms` animation delay → roll-card scan → stale-card guard (`>=2` value-exact matches vs. prior roll → up to 2 rescans `1100 ms` apart) → updates `RivenRight`.
     - `ChoiceConfirmed`: `1200 ms` delay → single-card rescan → stat-similarity attribution against `RivenLeft` vs. `RivenRight` to keep the chosen roll on `RivenLeft` and clear `RivenRight`.
     - 4-source weapon ID (Diorama `/Lotus/Weapons/...` → cycle dialog → card title OCR → bottom-right `"FITS IN"` plate OCR with transient `RivenRight` hide-before-capture).
   - `10 min` idle / `30 min` hard session cap; manual `F6` rescan.
   - In `Interactive Unlock` mode (`F7`), clicking a Similar WFM Listing opens its URL in the OS default browser, and the Auctions/Direct filter toggle is directly interactive on the card.
4. **`KimGuide` (replaced retired `ArbiSummary`):**
   - Auto-opens non-focus-stealing whenever Warframe 1999 / Old Peace KIM chat telemetry (`EE.log`) starts a conversation, seeded from synced `DialogueHistory` flags.
   - Displays the optimal choice path for the active `KimOptimizeMode` (`MaxChemistry` vs `RomanceAndTrust`) and per-group romance target, with one-click mode toggle and dismissal (`Esc` / close button). *(Legacy `overlay.toml` files containing `[roles.arbi_summary]` are migrated cleanly without error.)*
5. **`TradeNotification`:**
   - Fixed-geometry toast (optionally following global scale), configurable `duration_seconds` (default `10 s`, extended by `rep_extension_seconds = 5 s` while a WFM `+rep` offer is pending).
   - **FIFO queue (max 3)** for rapid back-to-back trades.
   - Pressing `F9` (or clicking `+Rep` while unlocked) updates the toast in place (`Sending...` → `Sent` / `Already Reviewed` / `User Not Found` / `Failed`).

## 4. Apache-2.0 OCR Engine (`warmon-ocr`) & WinRT Ensemble

- **100% Apache-2.0 ONNX Stack (Zero `AGPL-3.0` Models):**
  - **Detector:** `en_PP-OCRv3_det_infer.onnx` (`2.31 MiB`, Apache-2.0) — replaces WFHelper's `AGPL-3.0` `stat_line_detector.onnx`. Critical postprocessing invariants: DBNet unclip (`1.55`), explicit horizontal/vertical padding (`pad_x = 12 px`, `pad_y = 4 px`) so thin leading `-` curse signs are never clipped, and same-row horizontal box merging so `"+86.5%"` + element icon + `"Heat"` stay on one stat line.
  - **Primary Recognizer:** `en_PP-OCRv4_mobile_rec.onnx` (`7.33 MiB`, Apache-2.0, BGR, `H=48` CTC, 97 output classes). **Critical vocab invariant:** probe the ONNX output vocab dimension at load time and append `" "` when `dict.len() + 1 == vocab_dim` (`inference.yml` lists 95 chars + blank = 96, while index `96` is the trailing space from `CTCLabelDecode(use_space_char=True)`). Dictionary-driven so optional non-English packs drop in cleanly.
  - **Runtime (`ort 2.0.0-rc.15`):** `default-features = false, features = ["std", "ndarray", "load-dynamic", "api-24"]` with `ndarray = "0.17"`, `fast_image_resize = "6.2"`, official Microsoft CPU `onnxruntime.dll` / `libonnxruntime.so` (`v1.24.3+`), `GraphOptimizationLevel::Level3`, `inter_threads = 1`, `intra_threads = clamp(cores - 4, 2, 4)`. Note: `ort::init_from(path)?.build()?` returns an `Arc`-backed `Environment`, and `ort::Error<SessionBuilder>` is `!Send + !Sync` so map to owned error types.
- **In-Process Windows WinRT Dual-Reader Ensemble (`warmon-platform::SystemOcr`):**
  - `RoInitialize(RO_INIT_MULTITHREADED)` + `OcrEngine::TryCreateFromLanguage("en-US")` over in-memory `DataWriter` → `IBuffer` → `SoftwareBitmap::CreateCopyWithAlphaFromBuffer(Bgra8, Ignore)` / `CreateCopyFromBuffer(Gray8)` → `RecognizeAsync().join()` (zero temp files, zero PowerShell).
  - Runs in parallel with `en_PP-OCRv4_mobile_rec` on **Relic Rewards** and **Relic Era detection** on Windows; **Rivens** (all OSes) and all **Linux** scans run `en_PP-OCRv3_det` + `en_PP-OCRv4_mobile_rec`.
- **Verified Latency & Footprint Budget:** `9.64 MiB` total models + `13.55 MiB` CPU ORT dylib; ~`130–150 ms` 4-player Relic scans, ~`105 ms` Riven scans (`35/35` sign-strict tokens / `8/8` perfect cards verified in prototype).

## 5. Interactive Unlock, Anchoring & Structured Layout Studio (`overlay.toml`)

- **`Interactive Unlock` (`F7`):** All overlays start click-through. `F7` unlocks all currently visible overlays simultaneously, showing a subtle high-contrast frame, drag header, and `Lock (F7 / Esc)` pill, and automatically re-locks on `F7`, `Esc`, or clicking back into Warframe.
- **Game-relative normalized `Overlay Anchor`:** Saved per role as `(AnchorCorner, norm_x, norm_y)` relative to Warframe's client rect (plus a standalone fallback anchor for preview / `Companion HUD`), recalculated in physical pixels (`PerMonitorV2` on Windows; `output_logical` + fractional scale on Linux) and clamped inside live game bounds across monitor changes, resolution switches, and windowed ↔ borderless toggles.
- **Structured native GPUI customization (`overlay.toml`):**
  - *Shared per role:* `enabled`, `anchor`, `opacity` (`0.35–1.0`), `density` (`Compact` | `Full`), `scale` (`0.75–1.50` on the 5 scalable roles; optional global-scale toggle on `TradeNotification`).
  - *`RelicRewards`:* toggles for `plat_price`, `ducats`, `owned_count`, `mastery_badge`, `foundry_badge`, `vaulted_badge`, `set_progress_and_price`, `set_part_chips` (up to 6), `best_pick_footer`, plus section order (`[header, price_bar, status_chips, set_parts]`).
  - *`RelicPlanner`:* `max_cards` (`5`), `max_reward_rows` (`6`), toggles for `vaulted_badge`, `ducat_ev`, `owned_counts`, `drop_chances`.
  - *`RivenLeft` / `RivenRight`:* toggles for `stat_letter_grades`, `roll_progress_bars`, `roll_tier_badge`, `best_attributes_chips`, `similar_wfm_listings` (configurable row limit), `show_auctions_default`, plus section order (`[header, stats, best_attributes, similar_listings]`).
  - *`KimGuide` (replaced retired `ArbiSummary`):* `enabled`, `anchor` (`AnchorCorner`), `display_uuid` monitor selection, `opacity`, plus optimize mode (`MaxChemistry` | `RomanceAndTrust`) and per-group romance targets in `config.toml`.
  - *`TradeNotification`:* `duration_seconds` (`10`), `rep_extension_seconds` (`5`), toggles for `item_thumbnail`, `wfm_match_status`, `rep_offer_prompt`.
- **Settings Placement & Layout Studio + Onboarding:** Settings → **Overlay** embeds a native GPUI scaled 16:9 (or active game aspect) preview canvas for anchor dragging, opacity/density/scale/field/section-order controls, **"Reset Defaults"**, and per-role **"Test Trigger (Live on Screen)"**.

## 6. Global Hotkeys & Platform Backends

- **Actions & defaults:** `F8` Manual Relic Scan, `F7` Toggle `Interactive Unlock`, `F6` Riven Rescan, `F9` Trade `+Rep`, plus 2 unbound-by-default actions (`Toggle Relic Planner`, `Dismiss Active Overlays`). All configurable/disableable with conflict validation.
- **Process & contextual gating:** Global hotkeys register **only while `Warframe.x64.exe` is running**; `F9` (Trade `+Rep`) registers **only while a `TradeNotification` toast with an active `+rep` offer is visible**.
- **Backends:**
  - *Windows & Linux X11:* `global-hotkey 0.11` (`RegisterHotKey` on GPUI main Win32 thread / `XGrabKey` on X11) → `async_channel` → `cx.spawn`.
  - *Linux Wayland (KDE Plasma 6, GNOME 48+, Hyprland):* `ashpd` (`org.freedesktop.portal.GlobalShortcuts`).
  - *Linux wlroots / universal CLI (Sway, niri, scripting):* Pre-GPUI CLI `warmon trigger <action>` talking over the profile-scoped IPC socket (`$XDG_RUNTIME_DIR/warmon-<data-dir-hash>.sock`), with copyable compositor bind snippets surfaced in Settings.

## 7. Windows Tracking, Linux Tiered Fallback UX & `Overlay Health`

- **Windows tracking & capture:** Event-driven `SetWinEventHook` (`EVENT_SYSTEM_FOREGROUND`, `EVENT_OBJECT_LOCATIONCHANGE`, `EVENT_SYSTEM_MINIMIZESTART`/`END`) scoped to the live `Warframe.x64.exe` process/HWND + `500 ms` fallback reconciliation tick, using `PerMonitorV2` `GetClientRect` + `ClientToScreen` + `GetDpiForWindow`. Primary capture uses Win32 GDI `BitBlt` + `GetDIBits` (supporting direct sub-region crops for ~2.5× speedup and zero yellow capture border). Surfaces actionable warnings when Warframe runs elevated (UIPI) or in DirectX Exclusive Fullscreen.
- **Linux 3-tier overlay presentation (no XWayland re-exec):**
  1. `WaylandLayerShell` (Sway, Hyprland, niri, KDE Plasma 6 / KWin 6): native GPUI `WindowKind::LayerShell` (`Layer::Overlay`, `KeyboardInteractivity::None`) + `Window::set_input_region`.
  2. `X11ManagedOverlay` (native X11): `WindowKind::Normal` + `WindowDecorations::Client` + `_NET_WM_STATE_ABOVE | SKIP_TASKBAR` + XCB `XShape` `SK::INPUT`.
  3. `DegradedCompanion` (GNOME / Mutter Wayland where `zwlr_layer_shell_v1` is refused, or unsupported compositors): opens a single compact, auto-switching **`Companion HUD`** window backed by the same `Arc<OverlaySnapshot>` stream for a second monitor or WM-pinned corner.
- **Linux 4-tier capture & 6-tier game-bounds locator:**
  - *Capture:* `ext_image_copy_capture_v1` → `zwlr_screencopy_manager_v1` → `ashpd` ScreenCast + `pipewire` (`PersistMode::ExplicitlyRevoked` + persisted `restore_token`, single-in-flight request guard, `60 s` refusal cooldown, and **stale blank-frame recovery** invalidating the token after 3 consecutive low-variance frames before first content) → `x11rb` MIT-SHM.
  - *Game bounds:* Frame-size match → Sway (`SWAYSOCK`) / Hyprland / Niri (`NIRI_SOCKET`) IPC → `zwlr_foreign_toplevel_v1` + `zxdg_output_v1` → X11 `x11rb` tree (ignoring `(0, 0)` under `xwayland-satellite`/`NIRI_SOCKET`) → visual edge search (tiled niri columns) → 16:9 centered content clamp.
- **`Overlay Health` diagnostic snapshot:** Published to `warmon-ui` with `presentation_tier` (`Win32Topmost` | `WaylandLayerShell` | `X11ManagedOverlay` | `DegradedCompanion`), `capture_transport` (`Win32BitBlt` | `WaylandExtCopy` | `WaylandWlrScreencopy` | `PortalPipeWire` | `X11Shm` | `Unavailable`), `hotkey_backend` (`Win32GlobalHotkey` | `X11GlobalHotkey` | `WaylandPortalShortcuts` | `CliSocketOnly`), OCR asset readiness (including dev-build `cargo xtask stage-assets` hint when models/ORT dylib are absent), and typed actionable `warnings`.
