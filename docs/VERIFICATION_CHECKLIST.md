# WarMon — Live-Game Manual Verification Checklist

Automated CI (`headless-check`, `ui-check`, `ocr-golden`) verifies all pure domain logic, SQLite migrations/backups, mocked WFM/upstream networking, adversarial security/privacy rules, non-GPU `#[gpui::test]` store behavior, and real ONNX/WinRT OCR accuracy on both Windows and Linux.

This checklist gates the **human, live-OS, and live-Warframe verification** that CI cannot run: GPU rendering, transparent click-through overlays, real OS window tracking, capture permissions, live `DBWIN_BUFFER` / `PROTON_LOG=1` / read-only process memory scanning, global hotkeys, and native desktop toasts/audio.

Execute each Windows milestone section at the close of **M1–M6**, and execute the Linux live-desktop sections at **M4** and **M6**.

---

## M1 — Walking Skeleton, Catalog, World & Wiki

### Windows (Primary Local Verification)
- [ ] **Cold offline startup:** Launch `warmon` with network disconnected (with staged `seed-baseline.zst`); verify `Setup` renders cleanly, `World` pure-math timers tick smoothly via `ClockSlice`, and `Wiki` `FTS5` search (`Item`, `Place`, `Enemy`) returns results instantly.
- [ ] **Dev graceful degradation:** Launch a dev build without `.cache/seed/` or `.cache/ocr-assets/`; verify clean boot, live catalog hydration once online, and clear `Overlay Health` banner pointing to `cargo xtask stage-assets`.
- [ ] **Single-instance & profile isolation:** Re-launching `warmon` focuses/restores the running window; launching `warmon --data-dir <temp>` opens an independent second instance without lock collision.
- [ ] **Theming, scaling & `--safe-mode`:** Switch all 4 built-in presets (`Orokin Dark`, `Void Black`, `Orokin Light`, `High Contrast Dark`), edit a sparse `themes/*.toml` file and verify live hot-reload + WCAG AA warning badges, change UI scale (`85%`–`150%`), and confirm `--safe-mode` opens defaults without overwriting `config.toml`.
- [ ] **Tray lifecycle:** Enable `close_to_tray = true`, close main window, confirm tray icon remains responsive (*Show WarMon*, *Quit*); restore `close_to_tray = false` and confirm closing main window exits cleanly.

---

## M2 — Telemetry, Inventory & Progression

### Windows (Live Warframe)
- [ ] **Real-time `DBWIN_BUFFER` stream:** Launch Warframe; confirm `TelemetryHealth` shows `Active` with zero frame hitching or 10 s logger stall; test competing-listener detection warning when another DBWIN listener (e.g., DebugView) holds the buffer.
- [ ] **Opt-in `LiveMemory` read-only scan:** Switch `InventorySource` from `None` → `LiveMemory`; confirm resident-first `?accountId=&nonce=` scan succeeds while logged in, populates `Inventory` / `Foundry` / `Mastery` / `Syndicates`, caches `(pid, accountId, nonce)` in RAM only (zero disk/keyring/log leakage), and pauses completely when Warframe exits.
- [ ] **Post-EOM resident heap diffing:** Complete a non-hub mission in Warframe; confirm `Missions` records the positive reward diff within ~5 s with zero extra `inventory.php` HTTP calls; verify hub visits create no `Mission Run`.
- [ ] **Zero-memory-read fallbacks:** Test `InventoryFile` (`inventory.json`) and `AlecaFrame` (`lastData.dat` AES-128-CBC) watching + One-Time Import + single-account mismatch confirmation modal.
- [ ] **Windows DLL-injection mitigation:** Verify `Settings → General` **Block Third-Party DLL Injection** toggle displays `Restart required` and applies `SetProcessMitigationPolicy` cleanly across restart.

---

## M3 — WFM, Market, Stats & Rivens

### Windows (Live Account / WFM)
- [ ] **Native WFM sign-in & silent JWT rotation:** Sign in via native `Market` auth (and test guided manual browser-JWT import fallback); verify `SecretStore` holds `wfm.session` (absent from `config.toml`, `user.db`, and app logs) and `WfmSocket` connects cleanly.
- [ ] **Presence Hold & opt-in automation posture:** Toggle `Ingame` / `Online` / `Invisible` + timed **Presence Hold** from both titlebar pill and `Market` bar; restart WarMon and confirm hold expiration syncs across restarts; confirm auto-ingame and trade auto-close default to `false`.
- [ ] **OrderBookPanel & Bulk Sell Workbench:** Inspect a live item in `OrderBookPanel` (`Statistics` tab + `/w` copy), submit a **Post as Hidden (Draft)** order via `BulkSellWorkbench`, verify Red/Amber inventory-backing badges on `Market → Sell`, test **Bulk Reprice** dry-run floor protection, and close/delete the test draft cleanly.
- [ ] **Live Trade → 3-Stage Order Match:** Complete an in-game trade; verify `TradeCompleted` records in `Market Analysis`, links via 3-stage `Order Match`, and updates `Stats` without double-counting.
- [ ] **Rivens:** Verify decoded 30-bit `Riven Fingerprint`, `S..F` **Riven Grade**, 44bananas **Roll Tier** (and `?` fallback), `RivenDetail` rank `0..8` slider, and `Riven Finder` rate-budget indicator.

---

## M4 — OCR, Live Overlays, Hotkeys & Relics

### Windows (Live Borderless-Fullscreen Warframe)
- [ ] **`PerMonitorV2` tracking & click-through:** Launch Warframe in borderless fullscreen (test multi-monitor / DPI scaling if available); trigger overlays from `Settings → Overlay` **Test Trigger (Live on Screen)** and confirm crisp premultiplied transparency, zero DWM black/white flashes, zero focus stealing, and 100% mouse click-through into Warframe.
- [ ] **Win32 GDI `BitBlt` capture:** Confirm zero yellow Windows capture border during live scans; verify hide-before-capture prevents overlays from self-reading.
- [ ] **All 6 `Overlay Role`s live:**
  - `RelicRewards`: Complete a Void Fissure (and test manual `F8`); verify ~150 ms display with live Plat/Ducat/Owned/Mastery/Foundry/Vaulted badges and Best-Pick highlight.
  - `RelicPlanner`: Open Relic selection screen (including Omnia fissure); verify era resolution and `Relics` view `Push to Overlay` drift badge.
  - `RivenLeft` & `RivenRight`: Open Riven cycling screen + chat-linked Riven (and test `F6`); verify `35/35`-grade sign-strict `+`/`-` stats, roll comparison, choice attribution, and transient `RivenRight` hide during `"FITS IN"` plate OCR.
  - `TradeNotification`: Complete a trade; verify FIFO toast and `F9` `+Rep` in-place status update.
  - `ArbiSummary`: Trigger via Settings test (live host run verified in M5).
- [ ] **`F7` `Interactive Unlock` & Layout Studio:** Press `F7` while overlays are visible; verify drag-reposition, `Similar WFM Listing` click-through, and automatic re-lock on `F7` / `Esc` / clicking back into Warframe; confirm normalized `Overlay Anchor` persists across resolution changes.
- [ ] **Focus-loss auto-hide & elevated/fullscreen warnings:** Alt-Tab away from Warframe and confirm active modal overlays auto-hide and reappear on refocus; confirm actionable `Overlay Health` warning if Warframe runs elevated or in Exclusive Fullscreen.

### Linux (Live Desktop + Proton Warframe — M4 Gate)
- [ ] **Wayland `LayerShell` tier (Sway / Hyprland / niri / KDE Plasma 6):** Verify native `WindowKind::LayerShell` overlays render above borderless Warframe without stealing keyboard focus, toggle click-through cleanly via `set_input_region`, and re-position cleanly across fractional display scaling.
- [ ] **X11 `XShape` tier (native X11 session):** Verify `WindowKind::Normal` + `_NET_WM_STATE_ABOVE | SKIP_TASKBAR` + XCB `XShape` click-through without GPUI `PopUp` focus bugs.
- [ ] **GNOME / Mutter `DegradedCompanion` tier:** Verify `LayerShell` refusal cleanly falls back to the unified **`Companion HUD`** window and surfaces an accurate `Overlay Health` tier indicator.
- [ ] **4-tier Linux capture & PipeWire `restore_token`:** Verify `ext_image_copy_capture_v1` / `zwlr_screencopy` on wlroots/KWin and `ashpd` ScreenCast + `pipewire` on GNOME/portal compositors — including persisted `restore_token` across restart and automatic token invalidation after 3 blank frames.
- [ ] **Linux telemetry & memory reading:** Verify `PROTON_LOG=1` real-time stream (and Wine-truncated `...` line drop with `EE.log` fallback), `TelemetryHealth` copyable `PROTON_LOG=1 %command%` hint when missing, and `/proc/<pid>/mem` read-only scan (plus `ptrace_scope` hint when blocked).
- [ ] **Linux global hotkeys & CLI IPC:** Verify `ashpd` `GlobalShortcuts` (KDE 6 / Hyprland / GNOME 48+), `XGrabKey` (X11), and pre-GPUI `warmon trigger <action>` over `$XDG_RUNTIME_DIR/warmon-<hash>.sock`.

---

## M5 — Run Analysis, Notifications, Audio, Webhooks & Workspaces

### Windows (Live Verification)
- [ ] **Host Arbitration & Profit-Taker runs:** Complete or replay a live host **Arbitration Run** (verify pinned Live Run card, `ArbiSummary` overlay auto-show + **Open Details** deep-link, mission-diff `actual_vitus` auto-fill, **Vitus Luck** table, interactive GPUI minimap spawn overlay, and `tiny-skia` PNG summary export) and a **Profit-Taker Run** (verify per-squad PB badge, 4-phase splits, `Analytics` Sum of Best, and PNG export). Confirm `ClientNotHost` notice displays cleanly when joining as client.
- [ ] **WinRT AUMID toasts & audio:** Trigger **"Test Native Toast"** and **"Test Sound"** in `Settings → Notifications`; verify Start Menu `.lnk` (`WarMon.Desktop`) registers natively without PowerShell, clicking a toast focuses WarMon and executes its `NotificationAction`, Built-in/Custom `rodio` chimes pair with silent OS toasts (zero double chimes), and OS Focus Assist suppresses audio when `respect_os_dnd_for_audio = true`.
- [ ] **Webhooks & Quiet Hours:** Save a real Discord test webhook (stored strictly in `SecretStore`), verify **"Send Test Webhook"** delivers a rich embed with `allowed_mentions` locked, verify Quick Snooze and local **Quiet Hours** suppress native/audio while still logging to the **Notification History** bell popover.
- [ ] **Dashboard, Workspaces & Popouts:** Reorder `Dashboard` widgets, open whole-view (`World`, `Run Analysis`, `Market Alerts`) and section popouts (`Cycles`, `Fissures`, `Stats Charts`), verify `HWND_TOPMOST` pin toggle, switch named **Workspaces**, and verify monitor-clamped popout restoration.

---

## M6 — Imports/Exports, Privacy, Backup & Final Windows/Linux Parity Sign-Off

### Windows & Linux (Final Parity Gate)
- [ ] **Staged imports & rollback:** Import sample GDPR trade CSV/JSON (testing `MDY`/`DMY` preview toggle), AlecaFrame stats/trades (verifying `"Fill missing days only"` default), and a `.log.gz` `EE.log` archive; edit one imported trade in `AnalysisRowEditor`, trigger **Import Batch** rollback, and verify untouched rows delete while the edited trade is preserved.
- [ ] **Exports & privacy audit:** Export Trade Ledger CSV (confirming partner names redacted by default and `=cmd|...` cells neutralized with leading `'`), lossless 64-bit `inventory.json`, default-sanitized raw run log, and **Diagnostic Bundle** `.zip` — inspect every exported file and rotating app log to confirm **zero** leakage of `accountId`, `nonce`, WFM JWT, webhook URL, OS username/path, or player IGN.
- [ ] **OCR debug auto-purge:** Enable `ocr_debug_images_enabled`, trigger a scan, confirm only cropped ROI images save under `<data_dir>/debug/ocr/` (capped at 20), toggle off, and verify automatic purge.
- [ ] **User Backup & Restore:** Export a **User Backup** `.zip`, restore it into a clean `--data-dir`, verify `user.db` integrity and prompt for re-entering OS keyring secrets; test `Clear Caches` and `Factory Reset`.
- [ ] **Linux M6 desktop parity check:** Verify `zbus` `org.freedesktop.Notifications` toast + click activation, `ksni` tray icon, `rodio` audio, Wayland popout pin-toggle disabled tooltip (no silent fake), XDG autostart `.desktop`, and full `Diagnostic Bundle` / `User Backup` round-trip.
- [ ] **Release packaging & prototype retirement:** Run `cargo xtask stage-assets` and build `--release` on Windows and Linux (verifying hard-fail if any asset is tampered or missing), confirm `cargo deny check` reports zero `AGPL`/`GPL` dependencies, and delete the retired `.scratch/` archive.
