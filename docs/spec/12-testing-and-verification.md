# Testing, Fixture Replay & CI Verification Harness

Extends [ADR-0001](../adr/0001-workspace-crate-architecture-and-headless-seam.md) and locks deterministic verification gates across the Apache-2.0 OCR stack ([05-overlays-and-ocr.md](./05-overlays-and-ocr.md)) and all domain, storage, network, platform, app, and UI contracts.

## 1. Deterministic Clock Seam, Scenario Replay Fixtures & Property Tests

- **Clock & Time Seam:**
  - **`warmon-domain`** remains 100% pure and trait-free on time: `TelemetryReducer`, `OverlayOrchestrator`, and `NotificationRouter` accept explicit `now_ms: u64` / `Tick { now_ms }` inputs and return `next_deadline_ms` with zero OS clock reads.
  - **`warmon-network` & `warmon-app`** share one narrow `Clock` trait (`SystemClock` in production, controllable `FakeClock` paired with `tokio::time::pause()` in tests).
- **Two-Layer Scenario Fixtures (`tests/fixtures/scenarios/`):**
  - Data-driven scenario bundles (manifest + raw `EE.log`/DBWIN/Proton inputs with explicit virtual timestamps `t_ms`, `RealTime`/`File` source tags, and scripted fake OCR/HTTP outcomes) asserted via **`insta`** golden snapshots:
    1. **Pure Domain Replay (`warmon-domain`):**
       - `TelemetryReducer`: interleaved `EE.log` + Windows DBWIN `30 s` echo deduplication, Wine-truncated `PROTON_LOG=1` drop + `EE.log` fallback, bare-`\r` multi-item trade dialog splitting + PUA/mojibake stripping, `log_stamp`-aware back-to-back trade preservation, host vs. `ClientNotHost` **Arbitration Runs** + mid-run `.partial.log` salvage, 4-phase **Profit-Taker Runs** (`bugged`, `host_migration`, `Flight Unreliable`), and `RivenSessionEvent` roll/choice sequences.
       - `OverlayOrchestrator`: modal exclusivity across `RelicRewards` / `RelicPlanner` / `RivenLeft`+`RivenRight`, generation-token cancellation of stale OCR completions, hide-before-capture handshakes, `RelicRewards` retry/early-exit/card-count guard, Riven `RollConfirmed` stale-card rescans & `ChoiceConfirmed` similarity attribution, `F7` **Interactive Unlock** auto-relock, and `TradeNotification` FIFO queue (`max 3`) + `F9` `+rep` extension.
       - `NotificationRouter`: midnight-wrapping local **Quiet Hours**, `> 3` **Market Alert** burst coalescing, overlay/focus deduplication (in-game whispers vs. WFM DMs, WarMon focused → in-app toast), `native_only_while_game_running`, Quick Snooze, and `1.5 s` audio cooldown.
    2. **Wired Headless E2E (`warmon-app`):**
       - Boots `warmon-app` against real `SQLite :memory:`, local ephemeral HTTP/WS mocks, and `warmon-platform` / `warmon-ocr` `test-support` fakes to verify full vertical flows: `RelicRewardScreenOpened` → hide-before-capture → OCR → WFM `/top` → `OverlaySnapshot`; `TradeCompleted` → 3-stage **Order Match** → `TradeNotification` + `F9` `+rep`; interrupted **Bulk Sell Batch** `in_flight` startup reconciliation; and `LiveMemory` post-EOM resident heap diff → **Mission Run**.
- **Property Tests (`proptest` in `warmon-domain`):**
  - Targeted property-based tests for Riven 30-bit fixed-point encoding/decoding & grade bounds, **Vitus Luck** quantiles & percentile monotonicity, 8-rule **Safe-to-Sell** floor invariants, FIFO **Cost Lot** conservation of quantity & P&L, `Internal Path` normalization, and RFC-4180 CSV formula-injection neutralization.
- **Pre-GPUI CLI Replay Tool (`warmon replay`):**
  - Lightweight diagnostic subcommand dispatched before GPUI initialization that replays any `.log`, `.log.gz`, or Scenario Fixture through `TelemetryReducer` and prints structured JSON events and parsed runs for headless bug-report triage.
- **Zero-PII Fixture Hygiene:**
  - All committed fixtures (`EE.log` slices, `inventory.json`, `lastData.dat`, GDPR/AlecaFrame exports, OCR PNGs) must contain only synthetic/redacted IGNs, fake 24-hex OIDs, and dummy tokens — enforced by running the runtime `tracing` privacy scrubber assertions across `tests/fixtures/`.

## 2. Golden OCR Corpus, ONNX Asset Fetching & Two-Tier OCR Gates

- **Storage & Asset Management (Zero Git LFS):**
  - **Sanitized golden ROI screenshots + `tests/fixtures/ocr/manifest.json`** are committed directly in Git (stripped of IGNs/chat/desktop UI, kept compact).
  - **Apache-2.0 ONNX models (`en_PP-OCRv3_det`, `en_PP-OCRv4_mobile_rec`) and pinned Microsoft CPU ORT dylibs** are **not** committed to Git; `cargo xtask fetch-ocr-assets` downloads and SHA-256-verifies them into gitignored `.cache/ocr-assets/` (cached in CI via manifest hash).
- **Three-Suite Corpus Schema (`tests/fixtures/ocr/manifest.json`):**
  - Suites: `relic_rewards`, `relic_picker_era`, and `riven_cards`, tagging every fixture with `(resolution, aspect_ratio, ui_scale, source_license)`.
  - Seeded initially from sanitized Relic Reward and Riven fixtures verified in the OCR prototype and expanded during M4 with clean self-captured `1080p`/`1440p`/`21:9`/small-UI (`FlashDrawScale` `0.5–1.0`) and Relic Picker fixtures (including Omnia Lith-first and self-read rejection cases).
- **Two-Tier OCR Verification:**
  1. **Always-On Headless (`cargo test-headless`, zero ORT dylib):** Uses `ModelInference` and `PlatformOcr` fakes to verify frame preprocessing, DBNet unclip (`1.55`) + `pad_x = 12 px` / `pad_y = 4 px` row-merge, 97-class CTC space-probing decode, 3-tier layout geometry, catalog fuzzy matching, and `OverlayOrchestrator` OCR state transitions.
  2. **Dedicated Real-Inference Gate (`cargo xtask test-ocr` / CI `ocr-golden`):** Runs real `en_PP-OCRv3_det` + `en_PP-OCRv4_mobile_rec` on Linux & Windows (plus in-process WinRT `OcrEngine` ensemble on Windows) enforcing **hard dual accuracy gates** and **soft latency logging**:
     - `riven_cards` (ONNX): **`100%`** sign-strict token accuracy (`+`/`-`/decimal/stat preservation across all golden cards).
     - `relic_rewards` (ONNX + Windows WinRT ensemble): **`100%`** post-fuzzy-match **Catalog Item** resolution accuracy **plus** a raw-OCR exact-string floor (`>= 85%` on ONNX, tracking the `12/14` baseline) so preprocessing/CTC drift cannot hide behind fuzzy matching.
     - `relic_picker_era` (ONNX + Windows WinRT): **`100%`** era accuracy (`Lith`/`Meso`/`Neo`/`Axi`/`Requiem`/`Omnia`) with zero self-read false positives.
     - Latency timings are logged per run and fail only on extreme regressions (`> 3×` baseline).

## 3. Offscreen PNG Summary Card Regression & `warmon-ui` Automated Scope

- **Offscreen `tiny-skia` Summary Cards (Headless inside `cargo test-headless`):**
  - Embed a single permissive OFL-1.1 font pair (e.g., `Inter` + `JetBrains Mono`) from `assets/fonts/` via `include_bytes!` so Arbitration and Profit-Taker summary cards render with identical glyph metrics across Windows and Linux without touching OS system fonts.
  - Golden PNGs live under `tests/fixtures/goldens/cards/`, verified on image dimensions, non-blank bounds, and a tight per-pixel tolerance (`<= 2/255` channel delta allowed across `<= 0.5%` of pixels), refreshed explicitly via `UPDATE_GOLDENS=1`.
- **`warmon-ui` Automated Test Boundary (Dedicated UI Job, Outside `cargo test-headless`):**
  - Verifies compilation (`cargo clippy -p warmon-ui --all-targets -- -D warnings`), `build.rs` compile-time Fluent `.ftl` key/placeholder parity across `locales/en-US/*.ftl`, pure UI-layer unit tests (sparse TOML theme parsing + WCAG AA contrast math, `WarMonImageCache` `512`-texture/`128 MiB` LRU eviction, `workspaces.toml` validation, route history), and non-GPU `#[gpui::test]` store/entity tests (`UiStore` 8-slice targeted notifications, demand-driven `ClockSlice` ref-counting, `AppHandle` dispatch).
  - Full GPUI visual/overlay pixel rendering is intentionally excluded from CI and covered by [VERIFICATION_CHECKLIST.md](../VERIFICATION_CHECKLIST.md).

## 4. Mocked Network, SQLite Upgrade/Backup & Adversarial Security/Privacy Suites

All three pillars execute deterministically inside `cargo test-headless` with zero external network access:

1. **`warmon-network` Local Ephemeral Mocks:**
   - In-process `127.0.0.1` HTTP mock server + `tokio-tungstenite` WebSocket mock server with `FakeClock` / `tokio::time::pause()`.
   - Verifies WFM `2.5 req/s` token bucket (`burst 5`, `max 3` in-flight, `max 2` background), `P0–P3` preemption, single-flight coalescing, global `429 Retry-After` gate (`P0` fast-fail `> 10 s`), `12 req/min` Riven search sub-bucket, silent `Authorization` JWT rotation, `cf-mitigated: challenge` Turnstile detection, `WfmSocket` `30 s` ping / backoff reset after `60 s` / 3-strike auth hard-stop, DE Public Export LZMA `[5..13]` EOS header patching + ASCII control-char scrubbing, WFCD vaulted-flag patching, and all WFM quirks.
2. **`warmon-storage` Migration, Backup & Crash-Recovery Matrix:**
   - Real `SQLite :memory:` + `TempDir` tests covering clean init, **sequential forward upgrades from frozen historical `user.db` fixtures** (verifying `user.db.bak-v<old>` backup creation and zero data loss), corrupt/version-mismatched `cache.db` wipe-and-rebuild, dual-locale `FTS5` search, `sqlite3_backup` `.zip` **User Backup** + verified restore (`PRAGMA quick_check`, `user_version > CURRENT_SCHEMA_VERSION` rejection, zip-slip/symlink rejection, `user.db.bak-pre-restore`), `import_batches` rollback preserving user-edited trades, and **Bulk Sell Batch** `in_flight` crash reconciliation.
3. **Adversarial Security & Privacy Suite:**
   - **Webhook SSRF & DNS-pinned anti-rebinding:** Rejects non-HTTPS, embedded credentials, IPv4 loopback/RFC1918/link-local/CGNAT, IPv6 ULA/link-local/IPv4-mapped (`::ffff:127.0.0.1`), HTTP `302` redirect to `127.0.0.1`, simulated TOCTOU DNS rebinding via fake resolver, and Discord `@everyone` / `@here` mention injection (`allowed_mentions` lock).
   - **Runtime `tracing` Scrubber & `Diagnostic Bundle` Inspection:** Asserts zero leakage of `accountId`, `nonce`, `playerId`, JWTs, `Cookie`/`Authorization` headers, webhook URLs, OS user paths (raw and URL-encoded), or player IGNs in scrubbed app logs, sanitized run-log exports, and exported **Diagnostic Bundle** `.zip` archives.
   - **Import/Export Hardening:** Verifies RFC-4180 CSV formula neutralization (`=`, `+`, `-`, `@`, `\t`, `\r` prefixed with `'`), `50 MiB` inventory/trade caps, `2 MiB` customization cap with secret stripping, and `256 MiB` `.log.gz` gzip-bomb rejection.

## 5. `xtask` CLI, Blocking Windows+Linux CI Matrix & Upstream Canary

- **Developer `xtask` Command Surface (Opt-In Git Hooks Only):**
  - `cargo xtask check`: `cargo fmt --check`, `cargo clippy --workspace --exclude warmon-ui --all-targets -- -D warnings`, `cargo xtask check-deps` (`cargo metadata` guard enforcing the 7-crate DAG, zero `gpui`/`gpui-kit` outside `warmon-ui`, and audited `unsafe` submodules), `cargo deny check` (rejecting `AGPL`/`GPL` crates and checking advisories + model license metadata), and `cargo test-headless`.
  - `cargo xtask fetch-ocr-assets`: SHA-256-verified download of Apache-2.0 ONNX models and CPU ORT dylibs into `.cache/ocr-assets/`.
  - `cargo xtask build-seed`: Reproducibly fetches/assembles upstream catalog/Baro baselines into `.cache/seed/seed-baseline.zst` with sanity-floor validation and SHA-256 manifest output.
  - `cargo xtask stage-assets`: Convenience bootstrap running `fetch-ocr-assets` + `build-seed` (and enforcing hard-fail SHA-256 verification for release builds).
  - `cargo xtask test-ocr`: Runs the real-ORT (+ Windows WinRT) golden OCR accuracy & latency suite.
  - `cargo xtask check-upstream-schemas`: Non-blocking live schema-drift probe against read-only public endpoints (DE Public Export, WFCD, `browse.wf`, WFM `/v2/versions`).
- **GitHub Actions CI Matrix:**
  - **PR Blocking (`windows-latest` + `ubuntu-latest`):**
    1. `headless-check`: runs `cargo xtask check` (fmt, clippy, DAG/unsafe guard, `cargo deny`, `cargo test-headless`).
    2. `ui-check`: builds & tests `warmon-ui` (including `build.rs` `.ftl` validation, pure UI unit tests, and non-GPU `#[gpui::test]` store tests), plus Linux `--no-default-features` check verifying `linux-pipewire` optionality.
    3. `ocr-golden`: restores cached `.cache/ocr-assets/` via `xtask fetch-ocr-assets` and runs `cargo xtask test-ocr` on both OSes (enforcing WinRT ensemble on Windows).
  - **Scheduled / Manual Non-Blocking:** Weekly + `workflow_dispatch` `upstream-schema-canary` running `cargo xtask check-upstream-schemas` to surface upstream API format drift early without ever blocking PRs.
- **Live-Game Manual Smoke Checklist:** Versioned, milestone-gated human verification procedures live in [VERIFICATION_CHECKLIST.md](../VERIFICATION_CHECKLIST.md).
