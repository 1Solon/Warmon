# Read-Only Inventory Acquisition & Game Telemetry Event Pipeline

Architectural rationale is permanently recorded in [ADR-0002: Native Read-Only Inventory Acquisition and Pure `TelemetryReducer` Pipeline](../adr/0002-read-only-inventory-and-pure-telemetry-pipeline.md).

## 1. Read-Only Inventory Acquisition (`InventorySource`)

- **100% Native Rust, Zero External Helper Binary:** WarMon does **not** bundle, download, or spawn `warframe-api-helper.exe`. Live read-only process memory scanning is implemented natively in Rust inside `warmon-platform::GameMemoryReader` on both Windows and Linux, while preserving full zero-memory-read file-watching/import support for plain `inventory.json` and encrypted AlecaFrame `lastData.dat`.
- **Mutually Exclusive `InventorySource` Modes (Opt-In Default):**
  1. `None` *(fresh-install default)*: Inventory acquisition disabled until the user explicitly selects a source in onboarding or Settings. World, Market, Relic reward, Riven, and Arbitration overlays remain fully functional.
  2. `LiveMemory` *(explicit opt-in)*: Native read-only scan of `Warframe.x64.exe` for `?accountId=<24-hex>&nonce=<digits>` + HTTPS fetch from Digital Extremes.
     - **PID-scoped in-RAM nonce cache (`GameAuthToken`):** Cache `(pid, accountId, nonce)` strictly in RAM (never written to disk, SQLite, or OS keyring) for the lifetime of that `Warframe.x64.exe` PID. Only re-scan memory when the PID changes, `MainMenu::LoginDone result=true` fires, or `inventory.php` rejects the nonce (HTTP `401`/`403` or invalid payload).
     - **Post-mission resident heap diffing (`ResidentHeapSnapshot`, independently toggleable sub-option, default on once `LiveMemory` is opted in):** Zero DE HTTP calls. `3 s` after `MissionEnded` (non-hub), perform up to 2 resident-only heap scans (`1 s` apart) for Warframe's transient `"LastInventorySync":{"$oid":"<24-hex>"}` JSON copy, stitching adjacent readable regions (`[-8 MiB, +1 MiB]`), verifying `syncId` post-parse and freshness (`syncTime > baseline && syncTime >= endedAt - 30 s`), and diffing positive item/credit/Endo gains (excluding `PendingRecipes`, `PendingTrades`, `PersonalTechProjects`). When disabled or missed, pending missions fall back cleanly to `Approximate` attribution on the next regular inventory load.
  3. `InventoryFile` *(zero-memory-read)*: Watches an **explicit user-configured** `inventory.json` path (setup UI offers one-click auto-detect suggestions rather than silently scanning `Downloads`/`Desktop`/`Documents` in the background).
  4. `AlecaFrame` *(zero-memory-read)*: Watches an **explicit user-configured** `lastData.dat` path (auto-detect suggestion: `%LOCALAPPDATA%\AlecaFrame\lastData.dat` on Windows), decrypting AES-128-CBC + PKCS#7 in `warmon-domain` (key `"LEO-ALEC\tEO-ALEC"`, IV `"12FGB36-LE3-q=9\0"`).
- **File Ingestion & Lossless 64-Bit Preservation:**
  - Watch via OS file watcher (`notify`) with `500 ms` write-stability debounce + `2 s` stat-poll fallback on watcher failure, `50 MiB` cap, SHA-256 raw-content deduplication, recursive envelope unwrapping (`InventoryJson|inventoryJson|inventory_json|payload|data`, max depth 6), and shape validation (`Suits|RawUpgrades|Upgrades|Arcanes|LevelKeys|MiscItems`).
  - Preserve 64-bit integer fields (Nemesis `fp`, Riven seeds) natively via `u64`/`i64` parsing and retain compressed raw JSON text in SQLite (`inventory_raw_snapshots`, never automatically writing plaintext `inventory.json` to disk in `LiveMemory` mode) so manual exports are 100% lossless.
- **DE HTTP Endpoints, Polling & Backoff (`warmon-network::WarframeApiClient`):**
  - **Inventory:** `GET https://api.warframe.com/api/inventory.php?accountId=<24-hex>&nonce=<digits>` (fallback `mobile.warframe.com`), HTTPS-only, `User-Agent: Mozilla/5.0`, `Accept: application/json,*/*`, `30 s` timeout, `16 MiB` response cap.
  - **Polling schedule:** Normal interval **10 minutes**, persisted across restarts via `last_inventory_sync_at` in SQLite (defers initial poll by `10 min - age` when fresh). Zero scans/HTTP when Warframe is closed.
    - Local transient failures (`game-not-running`, `access-denied`, `not-logged-in` when `EE.log` lacks `"Logging in as "`): retry in **90 s**.
    - Logged-in scan misses (`token-not-found`, `crumbs-ambiguous`): **10 min** cooldown.
    - DE HTTP `429`/`5xx` or network errors: exponential backoff **10 min → 20 min → 30 min** cap, honoring `Retry-After` when present.
    - Fast login retry: on `MainMenu::LoginDone result=true`, invalidate any cached nonce and schedule a sync after **250 ms** if the last attempt failed or no sync has succeeded yet for the current PID.
  - **Public Profile / Codex endpoint:** Persist the user's `accountId` (captured from `LiveMemory`, `inventory.json`, `lastData.dat`, or manual entry) to support manual-refresh fetches of `https://api.warframe.com/cdn/getProfileViewingData.php?playerId=<24-hex>` (no nonce required, `60 s` client-side minimum interval, `20 s` timeout, `40 MiB` cap).

## 2. Memory-Scan Safety Guardrails (`warmon-platform::GameMemoryReader`)

- **Strictly read-only, never pausing the game:** Open handles with `PROCESS_QUERY_INFORMATION | PROCESS_VM_READ` on Windows and `O_RDONLY` `/proc/<pid>/mem` (or `process_vm_readv`) on Linux. Never call `WriteProcessMemory` or `ptrace(PTRACE_ATTACH)`.
- **Windows:**
  - *Post-EOM heap diffing:* Restrict strictly to `MEM_PRIVATE | PAGE_READWRITE` regions and enforce `K32QueryWorkingSetEx` (`residentOnly = true`) so cold committed pages are never paged back into Warframe.
  - *Authz token scan:* Pass 1 uses `residentOnly = true` (`4 MiB` chunks, `256 B` overlap) to preserve frame pacing at login; widen to full committed readable non-guard regions in Pass 2 only if Pass 1 finds zero matches. Accepts both `?accountId=` and `&accountId=` (24-hex + `&nonce=` + 1–24 digits), selecting the unique highest-frequency match down to `1x` (refusing ties as `crumbs-ambiguous`).
- **Linux:**
  - Parse `/proc/<pid>/maps` for `rw-p` regions `<= 4 GiB`, strictly excluding `/dev/*`, `[vvar*`, `[vdso]`, and `[vsyscall]`.
  - *Authz token scan:* Pass 1 scans anonymous mappings (`16 MiB` chunks, `256 B` overlap); Pass 2 widens to private file-backed `rw-p` mappings only if Pass 1 yields zero matches.
  - *Post-EOM heap diffing:* Restrict to anonymous `rw-p` mappings, filtering by `/proc/<pid>/pagemap` residency when readable, bounded by a hard `2 s` scan budget.

## 3. Unified Game Telemetry Event Pipeline

### Platform Adapters (`warmon-platform`, all backed by `test-support` fakes)
- **`GameProcessTracker`**: Discovers `Warframe.x64.exe` (Windows `EnumProcesses` + `QueryFullProcessImageNameW`; Linux `/proc/<pid>/comm` substring `"warframe"` handling 15-char `Warframe.x64.ex` truncation), tracks PID start/exit, and resolves `EE.log` / `EE.cfg` paths:
  - `WARMON_EE_LOG` env / config override → Windows `%LOCALAPPDATA%\Warframe\EE.log` → Linux scan across native/Flatpak/Snap Steam (`libraryfolders.vdf` + all `compatdata/<id>`), `~/.wine`, Heroic, Lutris, and Bottles (both `drive_c` and `pfx/drive_c`), picking newest `mtime` and re-probing every `60 s` if absent.
- **`DebugStreamSource` (Real-Time Stream)**:
  - *Windows (`DBWIN_BUFFER`, enabled by default with user opt-out toggle & `WARMON_DISABLE_DBWIN=1`):* Two-phase dedicated OS thread — idle (no `DBWIN_*` kernel objects created) while Warframe is closed; active at `THREAD_PRIORITY_HIGHEST` while running. On `WAIT_OBJECT_0`, immediately copy the 4096-byte buffer and call `SetEvent(DBWIN_BUFFER_READY)` **before** any PID filtering, UTF-8 decode, `DebugLineGate` check, or channel send. Pulse `SetEvent(DBWIN_BUFFER_READY)` on wait timeout and shutdown so Warframe's logger never stalls for 10 s.
  - *Linux (`PROTON_LOG=1`):* Tails `WARMON_PROTON_LOG` / config override / `~/steam-230410.log` (`250 ms` poll, `256 KiB` chunks, EOF on attach, inode/truncation tracking, `30 s` liveness window), unescapes ANSI/Wide `OutputDebugString[AW]`, and **drops Wine-truncated `...` lines** so complete `EE.log` disk lines handle multi-line trade dialogs cleanly.
  - Both apply the pre-channel `DebugLineGate` fast substring filter before sending `TelemetryInput::RealTimeLine` into `warmon-app`.
- **`LogFileWatcher` (Authoritative `EE.log` + `EE.cfg`)**:
  - Watches `EE.log` (`notify` + `500 ms` offset poll) preserving bare `\r` inside lines for trade-dialog splitting, and emits `FileReset` on truncation/rotation.
  - **Startup attach semantics:** Runs a bounded metadata-only **bootstrap scan** of existing `EE.log` strictly for session context (`"Logging in as "` login status, latest `activeMissionTag`, current `EE.cfg` `Flash.FlashDrawScale` in `[0.5, 1.0]` when `FlashDrawScaleMode = [DM]SM_CUSTOM`, and any active mid-run host header), then **seeks to EOF** for live triggers so WarMon never fires stale overlays, old whispers, or duplicate trades.
- **`GameMemoryReader`**: Narrow read-only trait exposing `read_authz(pid)` and `read_resident_inventory(pid)` with the guardrails in §2.

### Pure Domain Seam (`warmon-domain::TelemetryReducer`)
- **Single deterministic, clock- & deadline-driven reducer:**
  ```rust
  pub fn step(&mut self, input: TelemetryInput) -> ReducerOutput {
      // events: Vec<GameEvent>, next_deadline_ms: Option<u64>
  }
  ```
  where `TelemetryInput` is `BootstrapSnapshot | RealTimeLine | FileLine | FileReset | UiScaleRead | ProcessStarted | ProcessExited | Tick { now_ms }`.
- `warmon-app` feeds platform adapter outputs into `TelemetryReducer` and schedules a single Tokio `sleep_until(next_deadline_ms)` to deliver `TelemetryInput::Tick { now_ms }`, driving all debounces (`250 ms` relic reward, `300 ms` relic picker), cooldowns, `60 s` trade-dialog timeout, `15 s` Abort+EOM join window, `10 min` / `30 min` Riven caps, and `10 min` Arbi inactivity timeout with zero polling loops and 100% deterministic headless replay.
- Internally encapsulates `EeUptimeTracker` (`staleness_ms` computation), `30 s` `RealTime`/`File` echo deduplication, bare-`\r` trade dialog buffering + PUA/mojibake sanitization, `RivenLogStateMachine`, relic/whisper/mission trigger gates, and **file-only** `ArbiRunParser` + `ProfitTakerParser`.
- **5-Group `GameEvent` Catalog** (every event stamped with `observed_at_ms`, `source: TelemetrySource`, `staleness_ms`):
  1. *Session & Config:* `GameSessionStarted { pid }`, `GameSessionEnded`, `LoginCompleted`, `UiScaleChanged(Option<f32>)`, `LogTruncated`.
  2. *Overlay Triggers (real-time-first, staleness-gated):* `RelicRewardScreenOpened` (`250 ms` debounce, `2.5 s` cooldown, `3 s` post-picker suppression, dropped if `staleness_ms > 20 s`), `RelicRewardUiRendering`, `RelicRewardScreenClosed` (ignored if `staleness_ms > 5 s`), `RelicPickerOpened` / `RelicPickerClosed` (file poll skipped while real-time stream active; `800 ms` `InitMapping` entry guard), `ActiveFissureTagChanged(Option<MissionTag>)`, `RivenSessionEvent` (`Opened`, `WeaponVariantLoaded`, `DioramaReady`, `RollPending`, `RollConfirmed`, `ChoicePending`, `ChoiceConfirmed`, `DialogCancelled`, `Closed`, `ChatLinkOpened`, `ChatLinkClosed`).
  3. *Social & Trade:* `WhisperReceived { sender }` (`30 s` per-sender dedup, PUA glyph stripped), `TradePartnerDetected { partner }`, `TradeCompleted(ParsedTrade)` (`log_stamp`-aware `30 s` dedup preserving identical back-to-back trades).
  4. *Mission Lifecycle:* `MissionStarted { mission_type, location }`, `MissionEnded { kind: Completed | Aborted, is_hub }` (`30 s` echo dedup, `15 s` Abort+EOM join window; triggers post-EOM resident heap diff when enabled).
  5. *Host Run Trackers (`File`-only):* `ArbiRunUpdated` / `ArbiRunFinalized` (filtered to `host_telemetry && rotations >= 2`), `ProfitTakerRunUpdated` / `ProfitTakerRunFinalized` (filtered to `confirmed && host_telemetry && phases > 0`), `RunTelemetryUnavailable { kind: Arbi | ProfitTaker, reason: ClientNotHost }`.

### Crash-Safe Run-Log Archiving (`warmon-app` + `warmon-storage`)
- Active Arbitration and Profit-Taker host runs mirror raw `EE.log` lines to a crash-salvageable `.partial.log` (flushed every 200 lines; salvaged on restart if WarMon exited mid-run) and compress finalized runs to `<data_dir>/logs/runs/{arbi,pt}/<run_id>.log.gz`. SQLite stores structured summaries + archive path; manual `EE.log` segment imports replay through the exact same `TelemetryReducer` file-line path.

### Explicit `TelemetryHealth` Diagnostics (Published to `warmon-ui`)
- `real_time_status`: `Active`, `CompetingListenerDetected` (triggered when a `File` reward event arrives `> 3 s` stale while Windows DBWIN is attached), `DisabledByUser`, `UnavailableProtonLogMissing` (with copyable `PROTON_LOG=1 %command%` hint), `IdleGameClosed`.
- `memory_read_status`: `Ready`, `OptedOut`, `AccessDeniedElevated` (Windows elevation hint), `LinuxPtraceBlocked` (`cap_sys_ptrace` / `ptrace_scope=0` hint), `NotLoggedIn`, `TokenNotFound`, `IdleGameClosed`.
