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

/// Complete 4-group `GameEvent` catalog (`04-inventory-and-telemetry.md §3`).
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
    KimMessengerOpened,
    KimDialogueStarted {
        convo_id: String,
    },
    KimDialogueNodeVisited {
        node_id: usize,
        handle: String,
    },
    KimChoicesPopulated,
    KimDialogueSaved {
        convo_id: String,
    },
    KimDialogueClosed,
    KimDialogueQueued {
        character: String,
        convo_id: String,
    },
    KimSessionRecovered(BootstrapKimSession),
    GameWindowFocusChanged {
        focused: bool,
    },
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameEvent {
    pub observed_at_ms: u64,
    pub source: TelemetrySource,
    pub staleness_ms: u64,
    pub event: GameEventKind,
}

/// A single visited KIM node recovered during `EE.log` bootstrap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapKimNode {
    pub node_id: usize,
    pub handle: String,
    #[serde(default)]
    pub log_stamp: Option<String>,
}

/// Active in-progress KIM dialogue recovered from the tail of `EE.log` on startup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapKimSession {
    pub convo_id: String,
    #[serde(default)]
    pub started_stamp: Option<String>,
    #[serde(default)]
    pub started_uptime_ms: Option<u64>,
    #[serde(default)]
    pub last_uptime_ms: Option<u64>,
    pub visited_nodes: Vec<BootstrapKimNode>,
    #[serde(default)]
    pub choices_populated_since_node: u32,
    #[serde(default = "default_true")]
    pub game_focused: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BootstrapContext {
    pub logged_in: bool,
    pub active_fissure_tag: Option<String>,
    pub ui_scale: Option<f32>,
    #[serde(default)]
    pub active_kim: Option<BootstrapKimSession>,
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
    /// Notifies the reducer when the real-time debug stream (`DBWIN` / Proton log) transitions
    /// between active and unavailable/disabled so file-based telemetry resumes cleanly.
    RealTimeStatusChanged {
        active: bool,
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
        "Starting dialogue ",
        "RetroMessenger.lua",
        "Populating player choices",
        "Dialogue: Saving ",
        "Temporarily saving choices",
        "WM_ACTIVATEAPP ",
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

/// Recover an in-progress KIM dialogue session from the tail of `EE.log` when WarMon attaches
/// mid-conversation (e.g. after launching or restarting WarMon while a KIM chat is already open).
pub fn parse_bootstrap_kim_session(log_tail: &str) -> Option<BootstrapKimSession> {
    let mut active: Option<BootstrapKimSession> = None;
    let mut game_focused = true;

    for raw_line in log_tail.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        let uptime = parse_ee_uptime_ms(line);
        let uptime_ms = uptime.as_ref().map(|(ms, _)| *ms);
        let stamp = uptime.map(|(_, s)| s);

        if let Some(rest) = line.split("WM_ACTIVATEAPP ").nth(1) {
            let token = rest.split_whitespace().next().unwrap_or("");
            if token == "0" {
                game_focused = false;
            } else if token == "1" {
                game_focused = true;
            }
            continue;
        }

        if line.contains("Dialogue: Temporarily saving choices")
            || line.contains("RetroMessenger.lua: DBG: HudVis 0")
        {
            active = None;
            continue;
        }

        if let Some(rest) = line.split("Starting dialogue ").nth(1) {
            let convo_id = rest.split_whitespace().next().unwrap_or("").trim();
            if !convo_id.is_empty() && crate::kim_character_for_convo_id(convo_id).is_some() {
                active = Some(BootstrapKimSession {
                    convo_id: convo_id.to_owned(),
                    started_stamp: stamp,
                    started_uptime_ms: uptime_ms,
                    last_uptime_ms: uptime_ms,
                    visited_nodes: Vec::new(),
                    choices_populated_since_node: 0,
                    game_focused,
                });
            }
            continue;
        }

        if let Some(rest) = line.split("Dialogue: Saving ").nth(1) {
            let convo_id = rest.split_whitespace().next().unwrap_or("").trim();
            if active
                .as_ref()
                .is_some_and(|a| a.convo_id.eq_ignore_ascii_case(convo_id))
            {
                active = None;
            }
            continue;
        }

        if line.contains("Dialogue: Populating player choices") {
            if let Some(a) = active.as_mut() {
                a.choices_populated_since_node = a.choices_populated_since_node.saturating_add(1);
                if let Some(ms) = uptime_ms {
                    a.last_uptime_ms = Some(a.last_uptime_ms.map_or(ms, |prev| prev.max(ms)));
                }
            }
            continue;
        }

        if let Some(rest) = line.split("RetroMessenger.lua: Dialogue: ").nth(1)
            && let Some(after_node) = rest.strip_prefix("Node ")
            && let Some((num_part, after_comma)) = after_node.split_once(',')
            && let Ok(node_id) = num_part.trim().parse::<usize>()
            && let Some(a) = active.as_mut()
        {
            let handle = after_comma
                .trim()
                .strip_prefix("Delay ")
                .and_then(|s| s.split_once(' '))
                .map_or("", |(_, h)| h.trim())
                .to_owned();
            a.visited_nodes.push(BootstrapKimNode {
                node_id,
                handle,
                log_stamp: stamp,
            });
            a.choices_populated_since_node = 0;
            if let Some(ms) = uptime_ms {
                a.last_uptime_ms = Some(a.last_uptime_ms.map_or(ms, |prev| prev.max(ms)));
            }
        }
    }

    active.map(|mut a| {
        a.game_focused = game_focused;
        a
    })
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
    // KIM bootstrap vs real-time ordering & focus reconciliation.
    last_kim_lifecycle_uptime_ms: Option<u64>,
    last_focus_uptime_ms: Option<u64>,
    last_focus_state: Option<bool>,
}

impl TelemetryReducer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Process a single telemetry input deterministically, returning emitted `GameEvent`s and
    /// the earliest future `next_deadline_ms` requiring a `TelemetryInput::Tick`.
    #[must_use]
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
                if let Some(mut kim) = context.active_kim {
                    let boot_ts = kim.last_uptime_ms.or(kim.started_uptime_ms);
                    let superseded_by_live = match (self.last_kim_lifecycle_uptime_ms, boot_ts) {
                        (Some(live_ts), Some(bt)) => bt <= live_ts,
                        (Some(_), None) => true,
                        (None, _) => false,
                    };
                    let start_dedup = format!(
                        "kim_start:{}:{}",
                        kim.convo_id,
                        kim.started_stamp.as_deref().unwrap_or("")
                    );
                    let already_started = self
                        .dedup_seen
                        .get(&start_dedup)
                        .is_some_and(|&t| now_ms.saturating_sub(t) < ECHO_DEDUP_MS);
                    if !superseded_by_live && !already_started {
                        if let (Some(live_focus_ts), Some(live_focused)) =
                            (self.last_focus_uptime_ms, self.last_focus_state)
                            && boot_ts.is_none_or(|bt| live_focus_ts >= bt)
                        {
                            kim.game_focused = live_focused;
                        }
                        // Seed echo-dedup keys so subsequent buffered/real-time echoes of this
                        // recovered dialogue start or its nodes are suppressed.
                        self.dedup_seen.insert(start_dedup, now_ms);
                        for node in &kim.visited_nodes {
                            let node_dedup = format!(
                                "kim_node:{}:{}:{}",
                                node.node_id,
                                node.handle,
                                node.log_stamp.as_deref().unwrap_or("")
                            );
                            self.dedup_seen.insert(node_dedup, now_ms);
                        }
                        if let Some(bt) = boot_ts {
                            self.last_kim_lifecycle_uptime_ms = Some(
                                self.last_kim_lifecycle_uptime_ms
                                    .map_or(bt, |prev| prev.max(bt)),
                            );
                        }
                        events.push(make_event(
                            now_ms,
                            TelemetrySource::Bootstrap,
                            0,
                            GameEventKind::KimSessionRecovered(kim),
                        ));
                    }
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
                self.last_kim_lifecycle_uptime_ms = None;
                self.last_focus_uptime_ms = None;
                self.last_focus_state = None;
                self.dedup_seen.clear();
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
                self.last_kim_lifecycle_uptime_ms = None;
                self.last_focus_uptime_ms = None;
                self.last_focus_state = None;
                self.dedup_seen.clear();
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
            TelemetryInput::RealTimeStatusChanged { active } => {
                self.realtime_active = active;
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

        // ---- 4b. 1999 / The Old Peace KIM Messenger Events ----
        self.process_kim_line(now_ms, source, staleness_ms, stamp.as_deref(), line, events);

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

    fn record_kim_lifecycle_uptime(&mut self, uptime_ms: Option<u64>) {
        if let Some(ms) = uptime_ms {
            self.last_kim_lifecycle_uptime_ms = Some(
                self.last_kim_lifecycle_uptime_ms
                    .map_or(ms, |prev| prev.max(ms)),
            );
        }
    }

    fn process_kim_line(
        &mut self,
        now_ms: u64,
        source: TelemetrySource,
        staleness_ms: u64,
        stamp: Option<&str>,
        line: &str,
        events: &mut Vec<GameEvent>,
    ) {
        let uptime_ms = parse_ee_uptime_ms(line).map(|(ms, _)| ms);
        if let Some(rest) = line.split("WM_ACTIVATEAPP ").nth(1) {
            let token = rest.split_whitespace().next().unwrap_or("");
            if token == "0" || token == "1" {
                let focused = token == "1";
                if let Some(ms) = uptime_ms
                    && self.last_focus_uptime_ms.is_none_or(|prev| ms >= prev)
                {
                    self.last_focus_uptime_ms = Some(ms);
                    self.last_focus_state = Some(focused);
                }
                let dedup = format!("wm_activate:{token}:{}", stamp.unwrap_or(""));
                if !self.is_echo_dup(&dedup, now_ms) {
                    events.push(make_event(
                        now_ms,
                        source,
                        staleness_ms,
                        GameEventKind::GameWindowFocusChanged { focused },
                    ));
                }
            }
            return;
        }

        if line.contains("RetroMessenger.lua: DBG: HudVis 1") {
            let dedup = format!("kim_hud_open:{}", stamp.unwrap_or(""));
            if !self.is_echo_dup(&dedup, now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::KimMessengerOpened,
                ));
            }
            return;
        }

        if line.contains("Dialogue: Populating player choices") {
            self.record_kim_lifecycle_uptime(uptime_ms);
            let dedup = format!("kim_choices:{}", stamp.unwrap_or(""));
            if !self.is_echo_dup(&dedup, now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::KimChoicesPopulated,
                ));
            }
            return;
        }

        if line.contains("Dialogue: Temporarily saving choices")
            || line.contains("RetroMessenger.lua: DBG: HudVis 0")
        {
            self.record_kim_lifecycle_uptime(uptime_ms);
            let dedup = format!("kim_close:{}", stamp.unwrap_or(""));
            if !self.is_echo_dup(&dedup, now_ms) {
                events.push(make_event(
                    now_ms,
                    source,
                    staleness_ms,
                    GameEventKind::KimDialogueClosed,
                ));
            }
            return;
        }

        if let Some(rest) = line.split("Starting dialogue ").nth(1) {
            let convo_id = rest.split_whitespace().next().unwrap_or("").trim();
            if !convo_id.is_empty() {
                self.record_kim_lifecycle_uptime(uptime_ms);
                let dedup = format!("kim_start:{convo_id}:{}", stamp.unwrap_or(""));
                if !self.is_echo_dup(&dedup, now_ms) {
                    events.push(make_event(
                        now_ms,
                        source,
                        staleness_ms,
                        GameEventKind::KimDialogueStarted {
                            convo_id: convo_id.to_owned(),
                        },
                    ));
                }
            }
            return;
        }

        if let Some(rest) = line.split("Dialogue: Saving ").nth(1) {
            let convo_id = rest.split_whitespace().next().unwrap_or("").trim();
            if !convo_id.is_empty() {
                self.record_kim_lifecycle_uptime(uptime_ms);
                let dedup = format!("kim_save:{convo_id}:{}", stamp.unwrap_or(""));
                if !self.is_echo_dup(&dedup, now_ms) {
                    events.push(make_event(
                        now_ms,
                        source,
                        staleness_ms,
                        GameEventKind::KimDialogueSaved {
                            convo_id: convo_id.to_owned(),
                        },
                    ));
                }
            }
            return;
        }

        if let Some(rest) = line.split("RetroMessenger.lua: Dialogue: ").nth(1) {
            if let Some(after_node) = rest.strip_prefix("Node ") {
                // Format: "Node 2, Delay 1.940000057220459 KOLTrial_5115"
                if let Some((num_part, after_comma)) = after_node.split_once(',')
                    && let Ok(node_id) = num_part.trim().parse::<usize>()
                {
                    self.record_kim_lifecycle_uptime(uptime_ms);
                    let handle = after_comma
                        .trim()
                        .strip_prefix("Delay ")
                        .and_then(|s| s.split_once(' '))
                        .map_or("", |(_, h)| h.trim())
                        .to_owned();
                    let dedup = format!("kim_node:{node_id}:{handle}:{}", stamp.unwrap_or(""));
                    if !self.is_echo_dup(&dedup, now_ms) {
                        events.push(make_event(
                            now_ms,
                            source,
                            staleness_ms,
                            GameEventKind::KimDialogueNodeVisited { node_id, handle },
                        ));
                    }
                }
            } else if let Some((char_part, convo_part)) = rest.split_once(" has queued ") {
                let character = char_part.trim();
                let convo_id = convo_part.split_whitespace().next().unwrap_or("").trim();
                if !character.is_empty() && !convo_id.is_empty() {
                    let dedup = format!("kim_queue:{character}:{convo_id}:{}", stamp.unwrap_or(""));
                    if !self.is_echo_dup(&dedup, now_ms) {
                        events.push(make_event(
                            now_ms,
                            source,
                            staleness_ms,
                            GameEventKind::KimDialogueQueued {
                                character: character.to_owned(),
                                convo_id: convo_id.to_owned(),
                            },
                        ));
                    }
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

    #[test]
    fn parses_kim_retro_messenger_lines_and_dedups_realtime_echo() {
        let mut reducer = TelemetryReducer::new();
        let lines = [
            "24120.000 Script [Info]: RetroMessenger.lua: DBG: HudVis 1",
            "24129.959 Sys [Info]: Starting dialogue KayaRank1Convo1",
            "24129.960 Sys [Info]: Dialogue: Populating player choices",
            "24209.791 Script [Info]: RetroMessenger.lua: Dialogue: Node 2, Delay 1.940000057220459 KOLTrial_5115",
            "24220.248 Script [Info]: RetroMessenger.lua: Dialogue: Node 6, Delay 4.139999866485596 KOLTrial_5115",
            "24225.000 Sys [Info]: Dialogue: Populating player choices",
            "24234.301 Sys [Info]: Dialogue: Saving KayaRank1Convo1",
            "24234.541 Script [Info]: RetroMessenger.lua: Dialogue: Kaya has queued KayaRank1Convo2",
            "25830.066 Sys [Info]: Dialogue: Temporarily saving choices",
            "25830.865 Script [Info]: RetroMessenger.lua: DBG: HudVis 0",
            "25897.797 Sys [Info]: WM_ACTIVATEAPP 0",
            "25900.100 Sys [Info]: WM_ACTIVATEAPP 1",
        ];
        for line in lines {
            assert!(passes_debug_line_gate(line), "line rejected: {line}");
        }

        let mut emitted = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            let t = 1_000 + (idx as u64) * 100;
            // RealTime arrives first (instant), then File echo arrives 5s later.
            emitted.extend(
                reducer
                    .step(TelemetryInput::RealTimeLine {
                        now_ms: t,
                        line: (*line).to_owned(),
                    })
                    .events,
            );
            emitted.extend(
                reducer
                    .step(TelemetryInput::FileLine {
                        now_ms: t + 5_000,
                        line: (*line).to_owned(),
                    })
                    .events,
            );
        }

        assert_eq!(emitted.len(), 12);
        assert_eq!(emitted[0].event, GameEventKind::KimMessengerOpened);
        assert_eq!(
            emitted[1].event,
            GameEventKind::KimDialogueStarted {
                convo_id: "KayaRank1Convo1".into()
            }
        );
        assert_eq!(emitted[2].event, GameEventKind::KimChoicesPopulated);
        assert_eq!(
            emitted[3].event,
            GameEventKind::KimDialogueNodeVisited {
                node_id: 2,
                handle: "KOLTrial_5115".into()
            }
        );
        assert_eq!(
            emitted[4].event,
            GameEventKind::KimDialogueNodeVisited {
                node_id: 6,
                handle: "KOLTrial_5115".into()
            }
        );
        assert_eq!(emitted[5].event, GameEventKind::KimChoicesPopulated);
        assert_eq!(
            emitted[6].event,
            GameEventKind::KimDialogueSaved {
                convo_id: "KayaRank1Convo1".into()
            }
        );
        assert_eq!(
            emitted[7].event,
            GameEventKind::KimDialogueQueued {
                character: "Kaya".into(),
                convo_id: "KayaRank1Convo2".into()
            }
        );
        assert_eq!(emitted[8].event, GameEventKind::KimDialogueClosed);
        assert_eq!(emitted[9].event, GameEventKind::KimDialogueClosed);
        assert_eq!(
            emitted[10].event,
            GameEventKind::GameWindowFocusChanged { focused: false }
        );
        assert_eq!(
            emitted[11].event,
            GameEventKind::GameWindowFocusChanged { focused: true }
        );
    }

    #[test]
    fn disabling_realtime_stream_reenables_file_relic_selection() {
        let mut r = TelemetryReducer::new();
        // Activate real-time stream.
        let _ = r.step(TelemetryInput::RealTimeLine {
            now_ms: 1_000,
            line: "1.000 Sys [Info]: Logged in Tenno".into(),
        });
        // While real-time is active, FileLine RelicSelection Open is suppressed.
        let suppressed = r.step(TelemetryInput::FileLine {
            now_ms: 2_000,
            line: "2.000 Script [Info]: RelicSelection Open".into(),
        });
        assert!(
            !suppressed
                .events
                .iter()
                .any(|e| matches!(e.event, GameEventKind::RelicPickerOpened))
        );

        // Once real-time stream stops/disables, FileLine RelicSelection Open resumes immediately.
        let _ = r.step(TelemetryInput::RealTimeStatusChanged { active: false });
        let resumed = r.step(TelemetryInput::FileLine {
            now_ms: 3_000,
            line: "3.000 Script [Info]: RelicSelection Open".into(),
        });
        assert!(
            resumed
                .events
                .iter()
                .any(|e| matches!(e.event, GameEventKind::RelicPickerOpened))
        );
    }

    #[test]
    fn bootstrap_recovers_in_progress_kim_dialogue_and_ignores_saved_or_closed() {
        let mid_convo = "\
12382.971 Sys [Info]: Dialogue: Saving ArthurRank3Convo3\r\n\
12386.257 Sys [Info]: Dialogue: Temporarily saving choices \r\n\
12386.258 Sys [Info]: Starting dialogue EleanorRank3Convo5\r\n\
12399.844 Script [Info]: RetroMessenger.lua: Dialogue: Node 1266, Delay 1.72 Salem\r\n\
12413.668 Script [Info]: RetroMessenger.lua: Dialogue: Node 1275, Delay 4.35 Salem\r\n\
12418.030 Sys [Info]: Dialogue: Populating player choices\r\n\
12420.000 Sys [Info]: Dialogue: Populating player choices\r\n\
12422.000 Sys [Info]: Dialogue: Populating player choices\r\n\
12585.062 Sys [Info]: WM_ACTIVATEAPP 0\r\n\
12599.797 Sys [Info]: WM_ACTIVATEAPP 1\r\n";

        let recovered = parse_bootstrap_kim_session(mid_convo).expect("active KIM session");
        assert_eq!(recovered.convo_id, "EleanorRank3Convo5");
        assert_eq!(recovered.started_stamp.as_deref(), Some("12386.258"));
        assert_eq!(recovered.visited_nodes.len(), 2);
        assert_eq!(recovered.visited_nodes[1].node_id, 1275);
        assert_eq!(recovered.visited_nodes[1].handle, "Salem");
        assert_eq!(recovered.choices_populated_since_node, 3);
        assert!(recovered.game_focused);

        // Non-KIM dialogues must be ignored by bootstrap recovery.
        assert!(
            parse_bootstrap_kim_session(
                "100.000 Sys [Info]: Starting dialogue RandomQuestDialog\n"
            )
            .is_none()
        );

        let mut reducer = TelemetryReducer::new();
        let out = reducer.step(TelemetryInput::BootstrapSnapshot {
            now_ms: 10_000,
            context: BootstrapContext {
                active_kim: Some(recovered.clone()),
                ..Default::default()
            },
        });
        assert_eq!(out.events.len(), 1);
        assert!(matches!(
            &out.events[0].event,
            GameEventKind::KimSessionRecovered(s)
                if s.convo_id == "EleanorRank3Convo5"
                    && s.choices_populated_since_node == 3
                    && s.game_focused
        ));

        // Identical live/file echoes of the recovered start & nodes must be deduplicated.
        let dup_start = reducer.step(TelemetryInput::RealTimeLine {
            now_ms: 10_500,
            line: "12386.258 Sys [Info]: Starting dialogue EleanorRank3Convo5".into(),
        });
        assert_eq!(dup_start.events.len(), 0);
        let dup_node = reducer.step(TelemetryInput::FileLine {
            now_ms: 10_600,
            line:
                "12413.668 Script [Info]: RetroMessenger.lua: Dialogue: Node 1275, Delay 4.35 Salem"
                    .into(),
        });
        assert_eq!(dup_node.events.len(), 0);

        // Live close followed by an older buffered bootstrap snapshot must NOT reopen the chat.
        let mut reducer2 = TelemetryReducer::new();
        let _ = reducer2.step(TelemetryInput::RealTimeLine {
            now_ms: 20_000,
            line: "12450.000 Sys [Info]: Dialogue: Temporarily saving choices".into(),
        });
        let stale_boot = reducer2.step(TelemetryInput::BootstrapSnapshot {
            now_ms: 20_100,
            context: BootstrapContext {
                active_kim: Some(recovered),
                ..Default::default()
            },
        });
        assert_eq!(
            stale_boot.events.len(),
            0,
            "older bootstrap snapshot must not overwrite newer live close"
        );

        let saved =
            format!("{mid_convo}12610.000 Sys [Info]: Dialogue: Saving EleanorRank3Convo5\r\n");
        assert!(parse_bootstrap_kim_session(&saved).is_none());

        let closed =
            format!("{mid_convo}12610.000 Script [Info]: RetroMessenger.lua: DBG: HudVis 0\r\n");
        assert!(parse_bootstrap_kim_session(&closed).is_none());
    }
}
