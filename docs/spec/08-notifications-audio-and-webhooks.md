# Desktop Notifications, Audio Alerts, Webhooks & Quiet Hours

Extends [ADR-0001](../adr/0001-workspace-crate-architecture-and-headless-seam.md), [ADR-0003](../adr/0003-dual-sqlite-storage-and-persistence-boundary.md), and [ADR-0005](../adr/0005-overlay-orchestrator-structured-layout-and-tiered-fallback.md) with canonical terms **Notification Source**, **Quiet Hours**, **Notification History**, and **Webhook Target** in [GLOSSARY.md](../../GLOSSARY.md).

## 1. Pure `NotificationRouter` & 6-Source Dispatch Matrix (`warmon-domain` / `warmon-app`)

- **Pure, clock-driven router (`warmon-domain::NotificationRouter`):** Mirrors `TelemetryReducer` and `OverlayOrchestrator`. Accepts typed notification candidates, live gate context (Warframe running/focused, WarMon main window focused, OS DND/Focus Assist state, local clock, manual snooze deadline), and routing config, returning deterministic `NotificationEffect`s (native OS toast, in-app GPUI toast, audio playback, webhook enqueue, `notification_log` persistence). Orchestrated by `warmon-app` and fully testable headlessly with an injected clock.
- **6 Routable `Notification Source`s (+ `Test`):**
  1. `WorldState` (planetary cycles, Void Fissures, Baro Ki'Teer, Prime Resurgence / Varzia)
  2. `ArbiSchedule` (favorite Arbitration nodes & one-off scheduled occurrence reminders)
  3. `Whisper` (in-game whispers via `TelemetryReducer` & `warframe.market` DMs via `WfmSocket`)
  4. `TradeToast` (confirmed in-game trades)
  5. `MarketAlerts` (item price, **Riven Contract**, and Baro offering rules)
  6. `InventorySelections` (explicit user-triggered *"Share to Webhook"* summary of a Named **Saved Selection** in Inventory; defaults to webhook-only with no desktop toast/audio noise)
- **Per-Source Routing Matrix (`config.toml`):** Each source independently configures `native`, `sound`, and per-target `webhooks` toggles, while `TradeToast` also respects the independent in-game `TradeNotification` **Overlay** toggle in `overlay.toml`.

## 2. Per-Source Trigger Rules, Cooldowns, Burst Batching & Privacy Toggles

- **`WorldState`:**
  - *Planetary Cycles* (`Earth`, `Cetus`, `Orb Vallis`, `Cambion Drift`, `Duviri`): per-cycle toggle + optional target-phase filter + `lead_minutes` (`0..=30`, default `3`), deduped by `(cycle_id, transition_epoch_sec)`.
  - *Void Fissures:* structured filter rules (`tier`, `mission_type`, `steel_path: Any | Normal | SteelPath`, optional `planet`/`node`), deduped once per DE fissure `id`.
  - *Baro Ki'Teer & Prime Resurgence (Varzia):* opt-in arrival & departure-warning alerts (`2 h` / `30 min` before departure; Varzia rotation change), deduped by visit/rotation ID. Wishlist matches inside Baro's live stock route solely through `MarketAlerts` so they never double-fire under `WorldState`.
- **`ArbiSchedule`:**
  - Evaluates both favorite nodes (`user_pins(kind = 'favorite_arbi_node')`) and one-off occurrence reminders (`user_pins(kind = 'arbi_occurrence_alert')`, auto-pruned after elapsed), with `lead_minutes` (`0..=30`, default `5`), deduped by `(epoch_sec, node_id)`.
- **`Whisper` (In-Game Whispers & WFM DMs):**
  - *In-game whispers:* Driven by `GameEvent::WhisperReceived { sender }` (`30 s` per-sender dedup, PUA-stripped). Displays `"Whisper from <sender>"` with click-to-copy `/w <sender> `.
  - *WFM DMs:* Driven by `WfmSocket` (excluding self-sent messages), coalescing rapid messages from the same sender within `10 s` via toast replacement (`replaces_id` / tag replacement), with an opt-in `hide_dm_preview_in_notifications` streamer-privacy toggle (default `false`).
- **`MarketAlerts`:**
  - Deduped in `user.db::market_alert_seen(rule_id, seen_key)` (`order_id`, `contract_id`, or `visit_id:internal_path`), with configurable `re_alert_after_hours` (default `24 h`, or `Never` while the same listing persists) and automatic 30-day pruning of stale `seen` rows.
  - **Burst batching:** When a single poll surfaces `> 3` new matches for one rule, coalesce them into a single summary notification (`"N new matches for <rule>"` listing the top 3) instead of flooding toasts or webhooks.
- **`TradeToast` & `InventorySelections`:**
  - `TradeToast` fires once per `TradeCompleted` (respecting `TelemetryReducer`'s `log_stamp`-aware `30 s` dedup), with an opt-in `redact_partner_names_in_webhooks` privacy toggle (default `false`).
  - `InventorySelections` fires strictly on explicit user click, formatting selected item counts and total Platinum/Ducat value without leaking unselected holdings.

## 3. Native OS Toasts (Zero PowerShell, `warmon-platform::Notifier`)

- **Windows (100% In-Process WinRT + Native COM Shortcut):**
  - Registers a Start Menu `.lnk` carrying `PKEY_AppUserModel_ID = "WarMon.Desktop"` natively via Win32 COM (`IShellLinkW` + `IPropertyStore` + `IPersistFile`, zero PowerShell) so Windows Focus Assist / Priority List recognizes WarMon cleanly.
  - Dispatches toasts in-process via `windows::UI::Notifications::ToastNotificationManager` using standard `<toast duration="short|long">` (`5 s` / `25 s`) by default, paired with an optional explicit timer calling `ToastNotificationHistory::Remove(tag, group)` for shorter custom durations (`2–25 s`). Never uses `scenario="incomingCall"` by default; offers an explicit opt-in *"Keep visible up to 60 s (Reminder mode)"* using `scenario="reminder"`.
  - Handles toast activation callbacks to restore/focus WarMon and dispatch the toast's typed `NotificationAction`.
- **Linux (Pure-Rust D-Bus via `zbus`):**
  - Calls `org.freedesktop.Notifications.Notify` directly over `zbus` (zero GTK/`libnotify`), passing `desktop-entry: "warmon"`, `urgency`, `expire_timeout`, `replaces_id` for burst coalescing, and clickable default actions that focus WarMon and execute the same `NotificationAction`.

## 4. Suppression Gates, `Quiet Hours`, OS Focus Assist / DND & Quick Snooze

1. **Overlay & Focus Deduplication:**
   - *`TradeToast` vs. Desktop:* While Warframe is running and the in-game `TradeNotification` **Overlay** is enabled, desktop trade toasts default to **off** (controlled by independent opt-in `trade_desktop_notifications`, or automatic fallback only when the overlay is disabled/unavailable).
   - *In-game Whispers vs. WFM DMs:* In-game whispers suppress desktop toasts while Warframe is the foreground window unless `notify_ingame_whisper_while_focused = true`. WFM DMs notify even while Warframe is focused.
   - *WarMon Main Window Focused:* When WarMon's own main window is foreground, alert notifications render as non-intrusive **in-app `gpui-kit::Notification` toasts** instead of redundant native OS toasts (while still firing audio and webhooks as configured).
2. **Game-Running Gate:** Optional `native_only_while_game_running` toggle (default `false`) suppressing native OS toasts and audio whenever Warframe is closed, while continuing to fire configured webhooks and record **Notification History**.
3. **Local `Quiet Hours`:** Configurable daily local-time window (e.g., `23:00–08:00`, midnight-wrap aware, disabled by default). Suppresses native OS toasts and audio by default, leaves webhooks configurable (`suppress_webhooks_during_quiet_hours`, default `false`), and always records to **Notification History**.
4. **OS Focus Assist / DND Audio Awareness:** Native toasts obey Windows Focus Assist and Linux DE DND natively; before playing custom/built-in audio, `warmon-platform` checks OS quiet state (Windows `SHQueryUserNotificationState` / Focus Assist; best-effort Linux DND) gated by `respect_os_dnd_for_audio` (default `true`).
5. **Quick Snooze (RAM-Only):** 1-click **"Snooze Alerts"** control (`30 min` / `1 h` / `Until Restart`) in the titlebar notification bell popover and mirrored in the system tray menu, muting native toasts and audio while continuing to record **Notification History**.

## 5. Audio Alert Playback (`warmon-platform::AudioPlayer`)

- **Three Sound Modes** (global default + optional per-source mute or sound override):
  1. **Built-in chime *(default)*:** Clean royalty-free chime (`WAV`/`OGG`) embedded in the binary (`assets/sounds/`).
  2. **Custom audio file:** User-selected `.wav` / `.ogg` / `.flac` / `.mp3` validated `<= 5 MiB` and decodable on import, copied into `<data_dir>/sounds/` so moving or deleting the source file never breaks playback.
  3. **OS System Sound:** Delegates audio to the OS toast's default sound with zero `rodio` playback.
- **Worker & Anti-Double-Chime Rules:**
  - Plays Built-in/Custom audio via `rodio` on a dedicated non-blocking worker thread with a lazy output stream released after idle.
  - Whenever WarMon plays its own Built-in or Custom sound, native OS toasts are dispatched **silently** (`<audio silent="true"/>` on Windows; `suppress-sound: true` hint on Linux) to prevent double chimes.
  - Enforces master volume (`0.0..=1.0`) and a **`1.5 s` audio playback cooldown** to coalesce bursts into one chime.

## 6. Encrypted, SSRF-Safe `Webhook Target`s (`warmon-network::WebhookClient`)

- **Multi-Target Model:** Supports up to **5 named `Webhook Target`s**, each typed `Discord` or `Generic` with its own label, enabled toggle, subscribed **Notification Sources**, and optional Discord mention user ID.
- **Keyring-Only Secret Storage:** Webhook URLs live **exclusively in OS keyring (`SecretStore`)** under `webhook.<id>.url` — never in `config.toml`, SQLite, `tracing` logs, **User Backups**, or **Diagnostic Bundles**. `config.toml` stores only non-secret metadata plus a masked display preview (`https://host/...1234`). If `SecretStore` is unavailable/locked, webhook saving and sending disable cleanly with a warning (zero plaintext fallback).
- **DNS-Pinned, Zero-Redirect SSRF Defense:**
  - Enforces `https://` only and rejects embedded URL credentials or blocked IP literals.
  - Resolves DNS and blocks loopback, RFC1918 private networks, link-local (`169.254.0.0/16` / `fe80::/10`), CGNAT (`100.64.0.0/10`), IPv6 ULA (`fc00::/7`), multicast, unspecified, and IPv4-mapped IPv6 (`::ffff:...`) **both on save AND at send time** using pinned resolved socket addresses (`reqwest` custom resolver) to defeat TOCTOU DNS rebinding, with **HTTP redirects disabled (`Policy::none()`)**.
- **Payload Schemas & Safety:**
  - *`Discord`:* Structured embed (`title`, `description`, semantic source color, up to `25` fields, `footer: "WarMon"`, ISO-8601 `timestamp`), truncated safely within Discord limits (`description <= 4096`, `field.value <= 1024`, total `<= 6000`). Optional mention ID validates digits-only Snowflakes (`17..=20` digits) and always sends `allowed_mentions: { "parse": [], "users": ["<id>"] }` so `@everyone` / `@here` / role injection is impossible.
  - *`Generic`:* Versioned JSON envelope `{ schema_version: 1, event_id, source, kind, title, body, timestamp_utc, data }` with `Content-Type: application/json` and `X-WarMon-Event: <source>`.
- **Delivery Queue & Dead-Endpoint Circuit Breaker:**
  - Bounded FIFO queue (`32` items, drop-oldest with warning), per-target concurrency `1`, `10 s` timeout, up to `3` retries honoring HTTP `429` `Retry-After` / exponential backoff (never retrying permanent `4xx` except `408`/`429`).
  - After **`5` consecutive permanent `4xx` failures** (`401`/`403`/`404`), auto-pause the target (`PausedInvalidEndpoint`) and log one `App` notice in `notification_log` until the user fixes or re-enables it.

## 7. In-App `Notification History`, Click-to-Act Deep Links & `NotificationHealth`

- **Titlebar Bell Popover (`user.db::notification_log`, rolling 500-entry cap):**
  - Filter chips: `All`, `Trade`, `Messages`, `Market`, `World & Runs`, `App`.
  - Unread badge counts all logged alerts from user-enabled rules; supports per-item mark-read, *"Mark all read"*, *"Clear history"*, and Quick Snooze.
  - Every entry stores a typed `NotificationAction` in `payload_json` (e.g., `Navigate(Route::Market { tab: Alerts })`, `OpenItemSheet(slug)`, `Navigate(Route::RunAnalysis { run_id })`, `Navigate(Route::World { tab: Arbis })`, `CopyWhisperCommand { sender }`), shared identically between native OS toast activation and history row clicks.
- **`NotificationHealth` Diagnostics & Settings Tests:**
  - Published by `warmon-app` into `UiStore` reporting `native_backend`, `audio_backend`, `keyring_status`, `active_gate_state`, and per-target webhook health + queue depth.
  - Settings exposes gate-bypassing **"Test Native Toast"**, **"Test Sound"**, and per-target **"Send Test Webhook"** actions showing live HTTP status, latency, or SSRF rejection reason.
