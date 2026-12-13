//! Pure, clock- and deadline-driven `TelemetryReducer` (`ADR-0002`, `04-inventory-and-telemetry.md`).
//!
//! Zero OS handles, zero async timers, zero wall-clock reads — 100% deterministically replayable.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

const ECHO_DEDUP_MS: u64 = 30_000;
const RELIC_REWARD_DEBOUNCE_MS: u64 = 250;
const RELIC_REWARD_COOLDOWN_MS: u64 = 2_500;
const RELIC_POST_PICKER_SUPPRESS_MS: u64 = 3_000;
const RELIC_REWARD_MAX_STALENESS_MS: u64 = 20_000;
const RELIC_CLOSE_MAX_STALENESS_MS: u64 = 5_000;
const RELIC_PICKER_INIT_GUARD_MS: u64 = 800;
const TRADE_DIALOG_TIMEOUT_MS: u64 = 60_000;
const ABORT_EOM_JOIN_MS: u64 = 15_000;
const RIVEN_IDLE_CAP_MS: u64 = 10 * 60 * 1_000;
const RIVEN_HARD_CAP_MS: u64 = 30 * 60 * 1_000;
const ARBI_INACTIVITY_TIMEOUT_MS: u64 = 10 * 60 * 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetrySource {
    RealTime,
    File,
    Bootstrap,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionEndKind {
    Completed,
    Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Arbi,
    ProfitTaker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunUnavailableReason {
    ClientNotHost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RivenSessionEvent {
    Opened,
    WeaponVariantLoaded { internal_path: String },
    DioramaReady,
    RollPending,
    RollConfirmed,
    ChoicePending,
    ChoiceConfirmed,
    DialogCancelled,
    Closed,
    ChatLinkOpened,
    ChatLinkClosed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedTradeItem {
    pub name: String,
    pub quantity: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedTrade {
    pub partner: Option<String>,
    pub trade_type: String,
    pub plat_gained: i64,
    pub plat_spent: i64,
    pub given_items: Vec<ParsedTradeItem>,
    pub received_items: Vec<ParsedTradeItem>,
    pub log_stamp: Option<String>,
}

/// Complete 5-group `GameEvent` catalog (`04-inventory-and-telemetry.md §3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GameEventKind {
    // 1. Session & Config
    GameSessionStarted {
        pid: u32,
    },
    GameSessionEnded,
    LoginCompleted,
    UiScaleChanged {
        scale: Option<f32>,
    },
    LogTruncated,
    // 2. Overlay Triggers
    RelicRewardScreenOpened,
    RelicRewardUiRendering,
    RelicRewardScreenClosed,
    RelicPickerOpened,
    RelicPickerClosed,
    ActiveFissureTagChanged {
        tag: Option<String>,
    },
    RivenSession(RivenSessionEvent),
    // 3. Social & Trade
    WhisperReceived {
        sender: String,
    },
    TradePartnerDetected {
        partner: String,
    },
    TradeCompleted(ParsedTrade),
    // 4. Mission Lifecycle
    MissionStarted {
        mission_type: String,
        location: String,
    },
    MissionEnded {
        end_kind: MissionEndKind,
        is_hub: bool,
    },
    // 5. Host Run Trackers (File-only)
    ArbiRunUpdated {
        node_id: String,
        rotations: i32,
        drones_killed: i32,
    },
    ArbiRunFinalized {
        node_id: String,
        rotations: i32,
        drones_killed: i32,
        valid_enemies_killed: i32,
    },
    ProfitTakerRunUpdated {
        phases_completed: usize,
    },
    ProfitTakerRunFinalized {
        phases_completed: usize,
        total_ms: i64,
        bugged: bool,
        host_migration: bool,
    },
    RunTelemetryUnavailable {
        run_kind: RunKind,
        reason: RunUnavailableReason,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameEvent {
    pub observed_at_ms: u64,
    pub source: TelemetrySource,
    pub staleness_ms: u64,
    pub event: GameEventKind,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BootstrapContext {
    pub logged_in: bool,
    pub active_fissure_tag: Option<String>,
    pub ui_scale: Option<f32>,
    pub active_arbi_node: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TelemetryInput {
    BootstrapSnapshot {
        now_ms: u64,
        context: BootstrapContext,
    },
    RealTimeLine {
        now_ms: u64,
        line: String,
    },
    FileLine {
        now_ms: u64,
        line: String,
    },
    FileReset {
        now_ms: u64,
    },
    UiScaleRead {
        now_ms: u64,
        scale: Option<f32>,
    },
    ProcessStarted {
        now_ms: u64,
        pid: u32,
    },
    ProcessExited {
        now_ms: u64,
    },
    Tick {
        now_ms: u64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ReducerOutput {
    pub events: Vec<GameEvent>,
    pub next_deadline_ms: Option<u64>,
}

/// Fast pre-channel substring filter applied by Windows DBWIN and Linux Proton readers.
pub fn passes_debug_line_gate(line: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "MainMenu::LoginDone",
        "Logging in as ",
        "ProjectionRewardChoice",
        "RelicReward",
        "VoidProjection",
        "RelicSelection",
        "InitMapping",
        "EndOfMatch",
        "MissionFailed",
        "MissionComplete",
        "Aborted mission",
        "LoadOut",
        "Riven",
        "UpgradeDiorama",
        "ConfirmDialog",
        "TradeDialog",
        "Trade confirmed",
        "Are you sure you want to accept this trade",
        "You will receive:",
        "You will give:",
        "ChatRedux",
        "F::Whisper",
        "Whisper from ",
        "activeMissionTag",
        "VoidT",
    ];
    NEEDLES.iter().any(|n| line.contains(n))
}

/// Strip Warframe PUA platform glyphs (`U+E000..=U+F8FF`, `U+F0000..=U+FFFFD`), replacement chars,
/// and control/mojibake noise from player names and trade item labels.
pub fn strip_pua_and_mojibake(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            let cp = c as u32;
            let is_pua =
                (0xE000..=0xF8FF).contains(&cp) || (0x000F_0000..=0x000F_FFFD).contains(&cp);
            !is_pua && c != '\u{FFFD}' && (!c.is_control() || c == ' ')
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Parse `EE.cfg` for `Flash.FlashDrawScale` in `[0.5, 1.0]` when `FlashDrawScaleMode = [DM]SM_CUSTOM`.
pub fn parse_ee_cfg_ui_scale(cfg_text: &str) -> Option<f32> {
    let mut custom_mode = false;
    let mut draw_scale: Option<f32> = None;
    for line in cfg_text.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("FlashDrawScaleMode=") {
            let v = val.trim();
            custom_mode = v == "DSM_CUSTOM" || v == "MSM_CUSTOM";
        } else if let Some(val) = trimmed.strip_prefix("FlashDrawScale=")
            && let Ok(parsed) = val.trim().parse::<f32>()
            && (0.5..=1.0).contains(&parsed)
        {
            draw_scale = Some(parsed);
        }
    }
    if custom_mode { draw_scale } else { None }
}

/// Extract leading `EE.log` uptime seconds (`"1234.567 Sys [Info]: ..."`) -> `(uptime_ms, stamp)`.
fn parse_ee_uptime_ms(line: &str) -> Option<(u64, String)> {
    let tok = line.split_whitespace().next()?;
    if !tok.contains('.') {
        return None;
    }
    let secs: f64 = tok.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    Some(((secs * 1_000.0) as u64, tok.to_owned()))
}

#[derive(Debug, Default)]
struct PendingTradeDialog {
    opened_at_ms: u64,
    partner: Option<String>,
    plat_gained: i64,
    plat_spent: i64,
    given_items: Vec<ParsedTradeItem>,
    received_items: Vec<ParsedTradeItem>,
    log_stamp: Option<String>,
}

#[derive(Debug, Default)]
struct ActiveArbiTracker {
    node_id: String,
    host_telemetry: bool,
    rotations: i32,
    drones_killed: i32,
    valid_enemies_killed: i32,
    last_activity_ms: u64,
}

#[derive(Debug, Default)]
struct ActivePtTracker {
    confirmed: bool,
    host_telemetry: bool,
    started_at_ms: u64,
    phases_completed: usize,
    bugged: bool,
    host_migration: bool,
}

/// Single pure deterministic telemetry reducer (`step(input) -> ReducerOutput`).
#[derive(Debug, Default)]
pub struct TelemetryReducer {
    active_pid: Option<u32>,
    realtime_active: bool,
    last_realtime_ms: Option<u64>,
    // Uptime -> wall-clock anchor (`wall_ms - uptime_ms`) for staleness calculation.
    uptime_anchor_ms: Option<i64>,
    // Echo suppression maps.
    dedup_seen: HashMap<String, u64>,
    whisper_seen: HashMap<String, u64>,
    trade_seen: HashMap<String, u64>,
    // Relic reward / picker timing gates.
    pending_relic_reward_at_ms: Option<u64>,
    last_relic_reward_emitted_ms: Option<u64>,
    last_relic_picker_closed_ms: Option<u64>,
    last_init_mapping_ms: Option<u64>,
    // Trade dialog buffer.
    pending_trade: Option<PendingTradeDialog>,
    last_trade_partner: Option<String>,
    // Mission / Abort+EOM join.
    pending_abort_at_ms: Option<u64>,
    // Riven session caps.
    riven_session_started_ms: Option<u64>,
    riven_last_activity_ms: Option<u64>,
    // File-only host run trackers.
    active_arbi: Option<ActiveArbiTracker>,
    active_pt: Option<ActivePtTracker>,
}

impl TelemetryReducer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Process a single telemetry input deterministically, returning emitted `GameEvent`s and
    /// the earliest future `next_deadline_ms` requiring a `TelemetryInput::Tick`.
    pub fn step(&mut self, input: TelemetryInput) -> ReducerOutput {
        let mut events = Vec::new();
        match input {
            TelemetryInput::BootstrapSnapshot { now_ms, context } => {
                if let Some(tag) = context.active_fissure_tag {
                    events.push(make_event(
                        now_ms,
                        TelemetrySource::Bootstrap,
                        0,
                        GameEventKind::ActiveFissureTagChanged { tag: Some(tag) },
                    ));
                }
                if let Some(scale) = context.ui_scale {
                    events.push(make_event(
                        now_ms,
                        TelemetrySource::Bootstrap,
                        0,
                        GameEventKind::UiScaleChanged { scale: Some(scale) },
                    ));
                }
                if let Some(node) = context.active_arbi_node {
                    self.active_arbi = Some(ActiveArbiTracker {
                        node_id: node,
                        host_telemetry: true,
                        last_activity_ms: now_ms,
                        ..Default::default()
                    });
                }
            }
            TelemetryInput::ProcessStarted { now_ms, pid } => {
                self.active_pid = Some(pid);
                events.push(make_event(
                    now_ms,
                    TelemetrySource::System,
                    0,
                    GameEventKind::GameSessionStarted { pid },
                ));
            }
            TelemetryInput::ProcessExited { now_ms } => {
                self.active_pid = None;
                self.realtime_active = false;
                self.uptime_anchor_ms = None;
                self.riven_session_started_ms = None;
                self.riven_last_activity_ms = None;
                self.pending_trade = None;
                self.finalize_active_runs_on_exit(now_ms, &mut events);
                events.push(make_event(
                    now_ms,
                    TelemetrySource::System,
                    0,
                    GameEventKind::GameSessionEnded,
                ));
            }
            TelemetryInput::FileReset { now_ms } => {
                self.uptime_anchor_ms = None;
                self.pending_trade = None;
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::LogTruncated,
                ));
            }
            TelemetryInput::UiScaleRead { now_ms, scale } => {
                events.push(make_event(
                    now_ms,
                    TelemetrySource::System,
                    0,
                    GameEventKind::UiScaleChanged { scale },
                ));
            }
            TelemetryInput::RealTimeLine { now_ms, line } => {
                self.realtime_active = true;
                self.last_realtime_ms = Some(now_ms);
                self.process_line(now_ms, TelemetrySource::RealTime, &line, &mut events);
            }
            TelemetryInput::FileLine { now_ms, line } => {
                self.process_line(now_ms, TelemetrySource::File, &line, &mut events);
            }
            TelemetryInput::Tick { now_ms } => {
                self.handle_tick(now_ms, &mut events);
            }
        }

        let next_deadline_ms = self.compute_next_deadline();
        ReducerOutput {
            events,
            next_deadline_ms,
        }
    }

    fn compute_staleness(&mut self, now_ms: u64, line: &str) -> (u64, Option<String>) {
        let Some((uptime_ms, stamp)) = parse_ee_uptime_ms(line) else {
            return (0, None);
        };
        let candidate_anchor = (now_ms as i64) - (uptime_ms as i64);
        let anchor = match self.uptime_anchor_ms {
            Some(existing) if candidate_anchor >= existing => existing,
            _ => {
                self.uptime_anchor_ms = Some(candidate_anchor);
                candidate_anchor
            }
        };
        let event_wall_ms = (anchor + uptime_ms as i64).max(0) as u64;
        let staleness = now_ms.saturating_sub(event_wall_ms);
        (staleness, Some(stamp))
    }

    fn is_echo_dup(&mut self, key: &str, now_ms: u64) -> bool {
        if let Some(&prev) = self.dedup_seen.get(key)
            && now_ms.saturating_sub(prev) < ECHO_DEDUP_MS
        {
            return true;
        }
        self.dedup_seen.insert(key.to_owned(), now_ms);
        false
    }

    fn process_line(
        &mut self,
        now_ms: u64,
        source: TelemetrySource,
        line: &str,
        events: &mut Vec<GameEvent>,
    ) {
        let (staleness_ms, stamp) = self.compute_staleness(now_ms, line);

        // ---- 1. Login ----
        if ((line.contains("MainMenu::LoginDone") && line.contains("result=true"))
            || line.contains("Logging in as "))
            && !self.is_echo_dup("login_done", now_ms)
        {
            events.push(make_event(
                now_ms,
                source,
                staleness_ms,
                GameEventKind::LoginCompleted,
            ));
        }

        // ---- 2. Active Fissure Tag ----
        if let Some(pos) = line.find("activeMissionTag=") {
            let tag = line[pos + "activeMissionTag=".len()..]
                .split_whitespace()
                .next()
                .map(|s| s.trim_matches(|c| c == ',' || c == '"' || c == ';'))
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let key = format!("fissure_tag:{}", tag.as_deref().unwrap_or("none"));
            if !self.is_echo_dup(&key, now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::ActiveFissureTagChanged { tag },
                ));
            }
        }

        // ---- 3. Relic Reward & Relic Picker Overlay Triggers ----
        if line.contains("InitMapping") {
            self.last_init_mapping_ms = Some(now_ms);
        }

        if line.contains("ProjectionRewardChoice") && line.contains("Open") {
            if staleness_ms <= RELIC_REWARD_MAX_STALENESS_MS
                && !self.is_echo_dup("relic_reward_open", now_ms)
            {
                let suppressed_by_picker = self
                    .last_relic_picker_closed_ms
                    .is_some_and(|t| now_ms.saturating_sub(t) < RELIC_POST_PICKER_SUPPRESS_MS);
                let in_cooldown = self
                    .last_relic_reward_emitted_ms
                    .is_some_and(|t| now_ms.saturating_sub(t) < RELIC_REWARD_COOLDOWN_MS);
                if !suppressed_by_picker && !in_cooldown {
                    self.pending_relic_reward_at_ms = Some(now_ms + RELIC_REWARD_DEBOUNCE_MS);
                }
            }
        } else if line.contains("RelicReward") && line.contains("Rendering") {
            if !self.is_echo_dup("relic_reward_render", now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::RelicRewardUiRendering,
                ));
            }
        } else if line.contains("ProjectionRewardChoice") && line.contains("Close") {
            self.pending_relic_reward_at_ms = None;
            if staleness_ms <= RELIC_CLOSE_MAX_STALENESS_MS
                && !self.is_echo_dup("relic_reward_close", now_ms)
            {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::RelicRewardScreenClosed,
                ));
            }
        }

        if line.contains("RelicSelection") && line.contains("Open") {
            // File poll skipped while real-time stream active; 800 ms InitMapping entry guard.
            let skip_file = source == TelemetrySource::File && self.realtime_active;
            let in_init_guard = self
                .last_init_mapping_ms
                .is_some_and(|t| now_ms.saturating_sub(t) < RELIC_PICKER_INIT_GUARD_MS);
            if !skip_file && !in_init_guard && !self.is_echo_dup("relic_picker_open", now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::RelicPickerOpened,
                ));
            }
        } else if line.contains("RelicSelection")
            && line.contains("Close")
            && !self.is_echo_dup("relic_picker_close", now_ms)
        {
            self.last_relic_picker_closed_ms = Some(now_ms);
            events.push(make_event(
                now_ms,
                source,
                staleness_ms,
                GameEventKind::RelicPickerClosed,
            ));
        }

        // ---- 4. Riven Log State Machine ----
        self.process_riven_line(now_ms, source, staleness_ms, line, events);

        // ---- 5. Whispers & Bare-`\r` Multi-Item Trade Dialogs ----
        self.process_social_and_trade_line(
            now_ms,
            source,
            staleness_ms,
            stamp.as_deref(),
            line,
            events,
        );

        // ---- 6. Mission Lifecycle ----
        if line.contains("Aborted mission") {
            self.pending_abort_at_ms = Some(now_ms);
        } else if line.contains("EndOfMatch") || line.contains("MissionComplete") {
            let is_hub = line.contains("Relay")
                || line.contains("Dojo")
                || line.contains("Cetus")
                || line.contains("Fortuna");
            if !self.is_echo_dup("mission_eom", now_ms) {
                let kind = if self
                    .pending_abort_at_ms
                    .take()
                    .is_some_and(|t| now_ms.saturating_sub(t) <= ABORT_EOM_JOIN_MS)
                {
                    MissionEndKind::Aborted
                } else {
                    MissionEndKind::Completed
                };
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::MissionEnded {
                        end_kind: kind,
                        is_hub,
                    },
                ));
            }
        }

        // ---- 7. File-Only Host Run Trackers (Arbitration & Profit-Taker) ----
        if source == TelemetrySource::File {
            self.process_host_run_file_line(now_ms, line, events);
        }
    }

    fn process_riven_line(
        &mut self,
        now_ms: u64,
        source: TelemetrySource,
        staleness_ms: u64,
        line: &str,
        events: &mut Vec<GameEvent>,
    ) {
        let riven_ev = if line.contains("RivenCycleScreen::Open") {
            self.riven_session_started_ms = Some(now_ms);
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::Opened)
        } else if let Some(idx) = line.find("UpgradeDiorama:") {
            let path = line[idx + "UpgradeDiorama:".len()..].trim().to_owned();
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::WeaponVariantLoaded {
                internal_path: path,
            })
        } else if line.contains("RivenDioramaReady") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::DioramaReady)
        } else if line.contains("RivenRollPending") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::RollPending)
        } else if line.contains("RivenRollConfirmed") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::RollConfirmed)
        } else if line.contains("RivenChoicePending") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::ChoicePending)
        } else if line.contains("RivenChoiceConfirmed") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::ChoiceConfirmed)
        } else if line.contains("RivenDialogCancelled") {
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::DialogCancelled)
        } else if line.contains("RivenCycleScreen::Close") {
            self.riven_session_started_ms = None;
            self.riven_last_activity_ms = None;
            Some(RivenSessionEvent::Closed)
        } else if line.contains("RivenChatLink::Open") {
            self.riven_session_started_ms = Some(now_ms);
            self.riven_last_activity_ms = Some(now_ms);
            Some(RivenSessionEvent::ChatLinkOpened)
        } else if line.contains("RivenChatLink::Close") {
            self.riven_session_started_ms = None;
            self.riven_last_activity_ms = None;
            Some(RivenSessionEvent::ChatLinkClosed)
        } else {
            None
        };

        if let Some(ev) = riven_ev {
            let key = format!("riven:{ev:?}");
            if !self.is_echo_dup(&key, now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::RivenSession(ev),
                ));
            }
        }
    }

    fn process_social_and_trade_line(
        &mut self,
        now_ms: u64,
        source: TelemetrySource,
        staleness_ms: u64,
        stamp: Option<&str>,
        line: &str,
        events: &mut Vec<GameEvent>,
    ) {
        // In-game whisper detection (`F::Whisper` / `ChatRedux: Whisper from <sender>`).
        if let Some(pos) = line.find("Whisper from ") {
            let raw_sender = line[pos + "Whisper from ".len()..]
                .split([':', '\r', '\n'])
                .next()
                .unwrap_or_default();
            let sender = strip_pua_and_mojibake(raw_sender);
            if !sender.is_empty() {
                let is_dup = self
                    .whisper_seen
                    .get(&sender)
                    .is_some_and(|&t| now_ms.saturating_sub(t) < ECHO_DEDUP_MS);
                if !is_dup {
                    self.whisper_seen.insert(sender.clone(), now_ms);
                    events.push(make_event(
                        now_ms,
                        source,
                        staleness_ms,
                        GameEventKind::WhisperReceived { sender },
                    ));
                }
            }
        }

        // Trade partner detection.
        if let Some(pos) = line.find("TradeDialog: partner=") {
            let raw = line[pos + "TradeDialog: partner=".len()..]
                .split(['\r', '\n'])
                .next()
                .unwrap_or_default();
            let partner = strip_pua_and_mojibake(raw);
            if !partner.is_empty() {
                self.last_trade_partner = Some(partner.clone());
                if !self.is_echo_dup(&format!("trade_partner:{partner}"), now_ms) {
                    events.push(make_event(
                        now_ms,
                        source,
                        staleness_ms,
                        GameEventKind::TradePartnerDetected { partner },
                    ));
                }
            }
        }

        // Bare-`\r` multi-item trade confirmation dialog buffering.
        if line.contains("Are you sure you want to accept this trade")
            || line.contains("You will receive:")
            || line.contains("You will give:")
        {
            let mut dialog = PendingTradeDialog {
                opened_at_ms: now_ms,
                partner: self.last_trade_partner.clone(),
                log_stamp: stamp.map(ToOwned::to_owned),
                ..Default::default()
            };
            parse_trade_dialog_segments(line, &mut dialog);
            self.pending_trade = Some(dialog);
        }

        if line.contains("Trade confirmed")
            && let Some(dialog) = self.pending_trade.take()
        {
            let trade_type = if dialog.plat_gained > 0 && dialog.plat_spent == 0 {
                "sale"
            } else if dialog.plat_spent > 0 && dialog.plat_gained == 0 {
                "purchase"
            } else {
                "trade"
            }
            .to_owned();

            let parsed = ParsedTrade {
                partner: dialog.partner,
                trade_type,
                plat_gained: dialog.plat_gained,
                plat_spent: dialog.plat_spent,
                given_items: dialog.given_items,
                received_items: dialog.received_items,
                log_stamp: dialog.log_stamp.or_else(|| stamp.map(ToOwned::to_owned)),
            };

            // `log_stamp`-aware 30s dedup: suppresses identical RealTime+File echo while preserving
            // distinct back-to-back trades that carry different `log_stamp`s!
            let dedup_key = format!(
                "{:?}:{}:{}:{}:{:?}:{:?}",
                parsed.log_stamp,
                parsed.trade_type,
                parsed.plat_gained,
                parsed.plat_spent,
                parsed.given_items,
                parsed.received_items
            );
            let is_dup = self
                .trade_seen
                .get(&dedup_key)
                .is_some_and(|&t| now_ms.saturating_sub(t) < ECHO_DEDUP_MS);
            if !is_dup {
                self.trade_seen.insert(dedup_key, now_ms);
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::TradeCompleted(parsed),
                ));
            }
        }
    }

    fn process_host_run_file_line(&mut self, now_ms: u64, line: &str, events: &mut Vec<GameEvent>) {
        if line.contains("ArbitrationStart:") {
            let node_id = line
                .split("ArbitrationStart:")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .unwrap_or("SolNode0")
                .to_owned();
            let host = !line.contains("client=true");
            if !host {
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::RunTelemetryUnavailable {
                        run_kind: RunKind::Arbi,
                        reason: RunUnavailableReason::ClientNotHost,
                    },
                ));
                return;
            }
            self.active_arbi = Some(ActiveArbiTracker {
                node_id,
                host_telemetry: true,
                last_activity_ms: now_ms,
                ..Default::default()
            });
        } else if let Some(arbi) = self.active_arbi.as_mut() {
            if line.contains("Camper->") || line.contains("ArbiDroneKilled") {
                arbi.drones_killed += 1;
                arbi.last_activity_ms = now_ms;
            } else if line.contains("ArbiEnemyKilled") {
                arbi.valid_enemies_killed += 1;
                arbi.last_activity_ms = now_ms;
            } else if line.contains("ArbiRotationComplete") {
                arbi.rotations += 1;
                arbi.last_activity_ms = now_ms;
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::ArbiRunUpdated {
                        node_id: arbi.node_id.clone(),
                        rotations: arbi.rotations,
                        drones_killed: arbi.drones_killed,
                    },
                ));
            } else if line.contains("EndOfMatch") || line.contains("ArbitrationEnd") {
                let finished = self.active_arbi.take().expect("active arbi");
                if finished.host_telemetry && finished.rotations >= 2 {
                    events.push(make_event(
                        now_ms,
                        TelemetrySource::File,
                        0,
                        GameEventKind::ArbiRunFinalized {
                            node_id: finished.node_id,
                            rotations: finished.rotations,
                            drones_killed: finished.drones_killed,
                            valid_enemies_killed: finished.valid_enemies_killed,
                        },
                    ));
                }
            }
        }

        if line.contains("ProfitTakerStart") {
            let host = !line.contains("client=true");
            if !host {
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::RunTelemetryUnavailable {
                        run_kind: RunKind::ProfitTaker,
                        reason: RunUnavailableReason::ClientNotHost,
                    },
                ));
                return;
            }
            self.active_pt = Some(ActivePtTracker {
                confirmed: true,
                host_telemetry: true,
                started_at_ms: now_ms,
                phases_completed: 0,
                bugged: false,
                host_migration: false,
            });
        } else if let Some(pt) = self.active_pt.as_mut() {
            if line.contains("ProfitTakerPhaseComplete") {
                pt.phases_completed += 1;
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::ProfitTakerRunUpdated {
                        phases_completed: pt.phases_completed,
                    },
                ));
            } else if line.contains("HostMigration") {
                pt.host_migration = true;
            } else if line.contains("ProfitTakerBugged") {
                pt.bugged = true;
            } else if line.contains("ProfitTakerEnd") {
                let finished = self.active_pt.take().expect("active pt");
                if finished.confirmed && finished.host_telemetry && finished.phases_completed > 0 {
                    events.push(make_event(
                        now_ms,
                        TelemetrySource::File,
                        0,
                        GameEventKind::ProfitTakerRunFinalized {
                            phases_completed: finished.phases_completed,
                            total_ms: now_ms.saturating_sub(finished.started_at_ms) as i64,
                            bugged: finished.bugged,
                            host_migration: finished.host_migration,
                        },
                    ));
                }
            }
        }
    }

    fn handle_tick(&mut self, now_ms: u64, events: &mut Vec<GameEvent>) {
        if let Some(due) = self.pending_relic_reward_at_ms
            && now_ms >= due
        {
            self.pending_relic_reward_at_ms = None;
            self.last_relic_reward_emitted_ms = Some(now_ms);
            events.push(make_event(
                now_ms,
                TelemetrySource::System,
                0,
                GameEventKind::RelicRewardScreenOpened,
            ));
        }

        if let Some(ref dialog) = self.pending_trade
            && now_ms.saturating_sub(dialog.opened_at_ms) >= TRADE_DIALOG_TIMEOUT_MS
        {
            self.pending_trade = None;
        }

        if let (Some(started), Some(last)) =
            (self.riven_session_started_ms, self.riven_last_activity_ms)
            && (now_ms.saturating_sub(last) >= RIVEN_IDLE_CAP_MS
                || now_ms.saturating_sub(started) >= RIVEN_HARD_CAP_MS)
        {
            self.riven_session_started_ms = None;
            self.riven_last_activity_ms = None;
            events.push(make_event(
                now_ms,
                TelemetrySource::System,
                0,
                GameEventKind::RivenSession(RivenSessionEvent::Closed),
            ));
        }

        if let Some(ref arbi) = self.active_arbi
            && now_ms.saturating_sub(arbi.last_activity_ms) >= ARBI_INACTIVITY_TIMEOUT_MS
        {
            let finished = self.active_arbi.take().expect("active arbi");
            if finished.host_telemetry && finished.rotations >= 2 {
                events.push(make_event(
                    now_ms,
                    TelemetrySource::File,
                    0,
                    GameEventKind::ArbiRunFinalized {
                        node_id: finished.node_id,
                        rotations: finished.rotations,
                        drones_killed: finished.drones_killed,
                        valid_enemies_killed: finished.valid_enemies_killed,
                    },
                ));
            }
        }
    }

    fn finalize_active_runs_on_exit(&mut self, now_ms: u64, events: &mut Vec<GameEvent>) {
        if let Some(finished) = self.active_arbi.take()
            && finished.host_telemetry
            && finished.rotations >= 2
        {
            events.push(make_event(
                now_ms,
                TelemetrySource::File,
                0,
                GameEventKind::ArbiRunFinalized {
                    node_id: finished.node_id,
                    rotations: finished.rotations,
                    drones_killed: finished.drones_killed,
                    valid_enemies_killed: finished.valid_enemies_killed,
                },
            ));
        }
        if let Some(finished) = self.active_pt.take()
            && finished.confirmed
            && finished.host_telemetry
            && finished.phases_completed > 0
        {
            events.push(make_event(
                now_ms,
                TelemetrySource::File,
                0,
                GameEventKind::ProfitTakerRunFinalized {
                    phases_completed: finished.phases_completed,
                    total_ms: now_ms.saturating_sub(finished.started_at_ms) as i64,
                    bugged: finished.bugged,
                    host_migration: finished.host_migration,
                },
            ));
        }
    }

    fn compute_next_deadline(&self) -> Option<u64> {
        let mut deadlines = Vec::new();
        if let Some(d) = self.pending_relic_reward_at_ms {
            deadlines.push(d);
        }
        if let Some(ref d) = self.pending_trade {
            deadlines.push(d.opened_at_ms + TRADE_DIALOG_TIMEOUT_MS);
        }
        if let (Some(s), Some(l)) = (self.riven_session_started_ms, self.riven_last_activity_ms) {
            deadlines.push((l + RIVEN_IDLE_CAP_MS).min(s + RIVEN_HARD_CAP_MS));
        }
        if let Some(ref arbi) = self.active_arbi {
            deadlines.push(arbi.last_activity_ms + ARBI_INACTIVITY_TIMEOUT_MS);
        }
        deadlines.into_iter().min()
    }
}

fn make_event(
    observed_at_ms: u64,
    source: TelemetrySource,
    staleness_ms: u64,
    event: GameEventKind,
) -> GameEvent {
    GameEvent {
        observed_at_ms,
        source,
        staleness_ms,
        event,
    }
}

/// Split bare-`\r` Warframe trade confirmation dialogs into `given_items` / `received_items` + plat.
fn parse_trade_dialog_segments(line: &str, dialog: &mut PendingTradeDialog) {
    #[derive(Clone, Copy)]
    enum Section {
        None,
        Receiving,
        Giving,
    }
    let mut section = Section::None;
    let mut given_map: BTreeMap<String, i64> = BTreeMap::new();
    let mut recv_map: BTreeMap<String, i64> = BTreeMap::new();

    for raw_seg in line.split(['\r', '\n']) {
        let seg = strip_pua_and_mojibake(raw_seg);
        if seg.is_empty() {
            continue;
        }
        if seg.contains("You will receive:") {
            section = Section::Receiving;
            continue;
        }
        if seg.contains("You will give:") {
            section = Section::Giving;
            continue;
        }
        if seg.contains("Are you sure you want to accept") {
            continue;
        }
        let (name, qty) = parse_item_and_qty(&seg);
        if name.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("Platinum") {
            match section {
                Section::Receiving => dialog.plat_gained += qty,
                Section::Giving => dialog.plat_spent += qty,
                Section::None => {}
            }
        } else {
            match section {
                Section::Receiving => *recv_map.entry(name).or_insert(0) += qty,
                Section::Giving => *given_map.entry(name).or_insert(0) += qty,
                Section::None => {}
            }
        }
    }

    dialog.given_items = given_map
        .into_iter()
        .map(|(name, quantity)| ParsedTradeItem { name, quantity })
        .collect();
    dialog.received_items = recv_map
        .into_iter()
        .map(|(name, quantity)| ParsedTradeItem { name, quantity })
        .collect();
}

fn parse_item_and_qty(seg: &str) -> (String, i64) {
    let trimmed = seg.trim().trim_start_matches('-').trim();
    if let Some((left, right)) = trimmed.rsplit_once(" x ")
        && let Ok(q) = right.trim().replace(',', "").parse::<i64>()
    {
        return (left.trim().to_owned(), q.max(1));
    }
    if let Some((left, right)) = trimmed.split_once(' ')
        && let Some(num) = left.strip_suffix('x').or(Some(left))
        && let Ok(q) = num.replace(',', "").parse::<i64>()
    {
        return (right.trim().to_owned(), q.max(1));
    }
    (trimmed.to_owned(), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_reducer_echo_dedup_bare_cr_trade_and_back_to_back_snapshot() {
        let mut r = TelemetryReducer::new();
        let mut all_events = Vec::new();

        all_events.extend(
            r.step(TelemetryInput::ProcessStarted {
                now_ms: 1_000,
                pid: 4242,
            })
            .events,
        );

        // Interleaved RealTime + File echo for whisper (PUA glyph stripped, deduped within 30s).
        all_events.extend(
            r.step(TelemetryInput::RealTimeLine {
                now_ms: 2_000,
                line: "10.100 Script [Info]: Whisper from TennoBuyer\u{E000}: hi".into(),
            })
            .events,
        );
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 2_300,
                line: "10.100 Script [Info]: Whisper from TennoBuyer\u{E000}: hi".into(),
            })
            .events,
        );

        // Bare-`\r` multi-item trade dialog + confirmation (1st trade at stamp 20.500).
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 5_000,
                line: "20.100 Script [Info]: TradeDialog: partner=TennoBuyer\u{E001}".into(),
            })
            .events,
        );
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 5_200,
                line: "20.500 Script [Info]: Are you sure you want to accept this trade?\rYou will receive:\r150 Platinum\rYou will give:\rAsh Prime Set x 1\rBraton Prime Barrel x 2".into(),
            })
            .events,
        );
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 5_500,
                line: "20.800 Script [Info]: Trade confirmed".into(),
            })
            .events,
        );

        // Identical back-to-back trade at a NEW log_stamp 35.500 within 30s MUST be preserved!
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 10_200,
                line: "35.500 Script [Info]: Are you sure you want to accept this trade?\rYou will receive:\r150 Platinum\rYou will give:\rAsh Prime Set x 1\rBraton Prime Barrel x 2".into(),
            })
            .events,
        );
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 10_500,
                line: "35.800 Script [Info]: Trade confirmed".into(),
            })
            .events,
        );

        // Relic reward debounce (250ms) driven deterministically by next_deadline_ms.
        let out = r.step(TelemetryInput::RealTimeLine {
            now_ms: 12_000,
            line: "37.000 Script [Info]: ProjectionRewardChoice Open".into(),
        });
        assert_eq!(out.next_deadline_ms, Some(12_250));
        all_events.extend(out.events);
        all_events.extend(r.step(TelemetryInput::Tick { now_ms: 12_250 }).events);

        // Client-side Arbitration emits RunTelemetryUnavailable { ClientNotHost }.
        all_events.extend(
            r.step(TelemetryInput::FileLine {
                now_ms: 15_000,
                line: "40.000 Game [Info]: ArbitrationStart:SolNode181 client=true".into(),
            })
            .events,
        );

        // Verify counts + golden JSON shape via insta inline snapshot.
        let whispers: Vec<_> = all_events
            .iter()
            .filter(|e| matches!(e.event, GameEventKind::WhisperReceived { .. }))
            .collect();
        assert_eq!(whispers.len(), 1);

        let trades: Vec<_> = all_events
            .iter()
            .filter(|e| matches!(e.event, GameEventKind::TradeCompleted(_)))
            .collect();
        assert_eq!(
            trades.len(),
            2,
            "distinct log_stamp back-to-back trades preserved"
        );

        insta::assert_json_snapshot!(all_events, @r#"
        [
          {
            "observed_at_ms": 1000,
            "source": "system",
            "staleness_ms": 0,
            "event": {
              "kind": "game_session_started",
              "pid": 4242
            }
          },
          {
            "observed_at_ms": 2000,
            "source": "real_time",
            "staleness_ms": 0,
            "event": {
              "kind": "whisper_received",
              "sender": "TennoBuyer"
            }
          },
          {
            "observed_at_ms": 5000,
            "source": "file",
            "staleness_ms": 0,
            "event": {
              "kind": "trade_partner_detected",
              "partner": "TennoBuyer"
            }
          },
          {
            "observed_at_ms": 5500,
            "source": "file",
            "staleness_ms": 0,
            "event": {
              "kind": "trade_completed",
              "partner": "TennoBuyer",
              "trade_type": "sale",
              "plat_gained": 150,
              "plat_spent": 0,
              "given_items": [
                {
                  "name": "Ash Prime Set",
                  "quantity": 1
                },
                {
                  "name": "Braton Prime Barrel",
                  "quantity": 2
                }
              ],
              "received_items": [],
              "log_stamp": "20.500"
            }
          },
          {
            "observed_at_ms": 10500,
            "source": "file",
            "staleness_ms": 0,
            "event": {
              "kind": "trade_completed",
              "partner": "TennoBuyer",
              "trade_type": "sale",
              "plat_gained": 150,
              "plat_spent": 0,
              "given_items": [
                {
                  "name": "Ash Prime Set",
                  "quantity": 1
                },
                {
                  "name": "Braton Prime Barrel",
                  "quantity": 2
                }
              ],
              "received_items": [],
              "log_stamp": "35.500"
            }
          },
          {
            "observed_at_ms": 12250,
            "source": "system",
            "staleness_ms": 0,
            "event": {
              "kind": "relic_reward_screen_opened"
            }
          },
          {
            "observed_at_ms": 15000,
            "source": "file",
            "staleness_ms": 0,
            "event": {
              "kind": "run_telemetry_unavailable",
              "run_kind": "arbi",
              "reason": "client_not_host"
            }
          }
        ]
        "#);
    }

    #[test]
    fn ee_cfg_ui_scale_parses_custom_mode_only() {
        let custom = "FlashDrawScaleMode=DSM_CUSTOM\nFlashDrawScale=0.75\n";
        assert_eq!(parse_ee_cfg_ui_scale(custom), Some(0.75));
        let full = "FlashDrawScaleMode=DSM_FULL\nFlashDrawScale=0.75\n";
        assert_eq!(parse_ee_cfg_ui_scale(full), None);
    }
}
