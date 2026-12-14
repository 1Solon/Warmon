//! Pure Checklist Task definitions, Reset Window rollover state, and raw DE Inventory auto-completion evaluator.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::world::{
    CalendarDay, WorldStateSnapshot, coda_reset_at_ms, daily_reset_at_ms, tenet_reset_at_ms,
    weekly_reset_at_ms,
};

const MS_PER_DAY: u64 = 86_400_000;
const MS_PER_WEEK: u64 = 7 * MS_PER_DAY;
/// Kahl WeeklyMissions count weeks from Monday 2014-02-10 00:00 UTC.
const KAHL_EPOCH_MS: i64 = 1_391_990_400_000;

pub const MAX_CUSTOM_TASKS: usize = 30;
pub const MAX_CUSTOM_LABEL_LEN: usize = 60;
pub const MAX_TASK_TARGET: u32 = 99;
pub const CALENDAR_UPCOMING_DAY_CAP: usize = 15;

/// Section grouping on the Dailies board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecklistGroup {
    Daily,
    Nightwave,
    Alerts,
    Weekly,
    Vendors,
}

impl ChecklistGroup {
    pub const fn section_key(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Nightwave => "nightwave",
            Self::Alerts => "alerts",
            Self::Weekly => "weekly",
            Self::Vendors => "vendors",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Daily => "Daily",
            Self::Nightwave => "Nightwave",
            Self::Alerts => "Alerts",
            Self::Weekly => "Weekly",
            Self::Vendors => "Vendors",
        }
    }
}

/// Reset cadence driving a Checklist Task's Reset Window key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecklistPeriod {
    Daily,
    Weekly,
    Tenet,
    Coda,
    Sortie,
    Archon,
    SteelPath,
    Descendia,
    Calendar1999,
    Baro,
    Darvo,
    Varzia,
}

/// User-selectable period overrides (only plain clock-driven tasks may be retimed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecklistUserPeriod {
    #[default]
    Daily,
    Weekly,
}

impl From<ChecklistUserPeriod> for ChecklistPeriod {
    fn from(value: ChecklistUserPeriod) -> Self {
        match value {
            ChecklistUserPeriod::Daily => Self::Daily,
            ChecklistUserPeriod::Weekly => Self::Weekly,
        }
    }
}

/// Built-in Checklist Task descriptor mirroring WFHelper's 27-task catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinTaskDef {
    pub id: &'static str,
    pub label: &'static str,
    pub period: ChecklistPeriod,
    pub target: u32,
    pub wiki: Option<&'static str>,
    pub group_override: Option<ChecklistGroup>,
}

impl BuiltinTaskDef {
    pub const fn group(&self) -> ChecklistGroup {
        if let Some(g) = self.group_override {
            return g;
        }
        group_for_period(self.period)
    }
}

pub const fn group_for_period(period: ChecklistPeriod) -> ChecklistGroup {
    match period {
        ChecklistPeriod::Baro
        | ChecklistPeriod::Darvo
        | ChecklistPeriod::Varzia
        | ChecklistPeriod::Tenet
        | ChecklistPeriod::Coda => ChecklistGroup::Vendors,
        ChecklistPeriod::Weekly
        | ChecklistPeriod::SteelPath
        | ChecklistPeriod::Archon
        | ChecklistPeriod::Descendia
        | ChecklistPeriod::Calendar1999 => ChecklistGroup::Weekly,
        ChecklistPeriod::Daily | ChecklistPeriod::Sortie => ChecklistGroup::Daily,
    }
}

/// Complete 27 built-in Checklist Tasks matching WFHelper's Dailies board.
pub const BUILTIN_CHECKLIST_TASKS: &[BuiltinTaskDef] = &[
    // Daily (5)
    BuiltinTaskDef {
        id: "sortie",
        label: "Sortie",
        period: ChecklistPeriod::Sortie,
        target: 1,
        wiki: Some("Sortie"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "spIncursions",
        label: "Steel Path Incursions",
        period: ChecklistPeriod::Daily,
        target: 5,
        wiki: Some("Steel Path"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "simaris",
        label: "Cephalon Simaris",
        period: ChecklistPeriod::Daily,
        target: 1,
        wiki: Some("Cephalon Simaris"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "syndicateStanding",
        label: "Syndicate standing cap",
        period: ChecklistPeriod::Daily,
        target: 1,
        wiki: Some("Syndicate"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "dailyFocus",
        label: "Daily Focus cap",
        period: ChecklistPeriod::Daily,
        target: 1,
        wiki: Some("Focus"),
        group_override: None,
    },
    // Weekly (13)
    BuiltinTaskDef {
        id: "archonHunt",
        label: "Archon Hunt",
        period: ChecklistPeriod::Archon,
        target: 1,
        wiki: Some("Archon Hunt"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "circuitNormal",
        label: "The Circuit (Normal)",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("The Circuit"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "circuitSteelPath",
        label: "The Circuit (Steel Path)",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("The Circuit"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "netracells",
        label: "Netracells",
        period: ChecklistPeriod::Weekly,
        target: 5,
        wiki: Some("Netracell"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "deepArchimedea",
        label: "Deep Archimedea",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Deep Archimedea"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "temporalArchimedea",
        label: "Temporal Archimedea",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Temporal Archimedea"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "kahl",
        label: "Break Narmer (Kahl)",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Kahl's Garrison"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "clem",
        label: "Help Clem",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Clem"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "ayatanHunt",
        label: "Ayatan Treasure Hunt",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Maroo"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "descendiaNormal",
        label: "The Descendia (Normal)",
        period: ChecklistPeriod::Descendia,
        target: 1,
        wiki: Some("The Descendia"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "descendiaSteelPath",
        label: "The Descendia (Steel Path)",
        period: ChecklistPeriod::Descendia,
        target: 1,
        wiki: Some("The Descendia"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "calendar1999",
        label: "1999 Calendar tasks",
        period: ChecklistPeriod::Calendar1999,
        target: 1,
        wiki: Some("1999 Calendar"),
        group_override: None,
    },
    BuiltinTaskDef {
        id: "steelPathHonors",
        label: "Steel Path Honors (Teshin)",
        period: ChecklistPeriod::SteelPath,
        target: 1,
        wiki: Some("Teshin"),
        group_override: None,
    },
    // Vendors (9)
    BuiltinTaskDef {
        id: "palladino",
        label: "Palladino (Iron Wake)",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Palladino"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "acrithis",
        label: "Acrithis weekly stock",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Acrithis"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "bird3",
        label: "Bird 3 Archon Shard",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Bird 3"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "yonta",
        label: "Yonta weekly Kuva trade",
        period: ChecklistPeriod::Weekly,
        target: 1,
        wiki: Some("Archimedean Yonta"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "tenetMelee",
        label: "Tenet melee rotation (Ergo Glast)",
        period: ChecklistPeriod::Tenet,
        target: 1,
        wiki: Some("Ergo Glast"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "codaWeapons",
        label: "Coda weapon rotation (Eleanor)",
        period: ChecklistPeriod::Coda,
        target: 1,
        wiki: Some("Coda Weapons"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "baro",
        label: "Visit Baro Ki'Teer",
        period: ChecklistPeriod::Baro,
        target: 1,
        wiki: Some("Baro Ki'Teer"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "varzia",
        label: "Visit Varzia",
        period: ChecklistPeriod::Varzia,
        target: 1,
        wiki: Some("Prime Resurgence"),
        group_override: Some(ChecklistGroup::Vendors),
    },
    BuiltinTaskDef {
        id: "darvo",
        label: "Buy Darvo's Deal",
        period: ChecklistPeriod::Darvo,
        target: 1,
        wiki: Some("Darvo"),
        group_override: Some(ChecklistGroup::Vendors),
    },
];

/// User-defined Checklist Task persisted in `DailiesTrackerState`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomChecklistTask {
    pub id: String,
    pub label: String,
    pub period: ChecklistUserPeriod,
    pub target: u32,
}

/// Stored manual count scoped to a Reset Window key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistEntry {
    pub key: String,
    pub count: u32,
}

/// Persisted Dailies board state stored in `user.db::user_pins(kind = 'dailies_state')`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailiesTrackerState {
    #[serde(default)]
    pub progress: BTreeMap<String, ChecklistEntry>,
    #[serde(default)]
    pub hidden: BTreeSet<String>,
    #[serde(default)]
    pub periods: BTreeMap<String, ChecklistUserPeriod>,
    #[serde(default)]
    pub custom: Vec<CustomChecklistTask>,
    #[serde(default)]
    pub collapsed: BTreeSet<String>,
    #[serde(default)]
    pub seq: u64,
}

/// Build a Reset Window key from a prefix and non-zero epoch ms timestamp.
pub fn expiry_window_key(prefix: &str, ts_ms: Option<u64>) -> Option<String> {
    let ts = ts_ms.filter(|&v| v > 0)?;
    Some(format!("{prefix}:{ts}"))
}

/// Resolve the active Reset Window key for a `ChecklistPeriod`.
/// Returns `None` when a World-State-driven window hasn't loaded yet.
pub fn reset_window_key(
    period: ChecklistPeriod,
    now_ms: u64,
    world: &WorldStateSnapshot,
) -> Option<String> {
    match period {
        ChecklistPeriod::Daily => Some(format!("daily:{}", daily_reset_at_ms(now_ms))),
        ChecklistPeriod::Weekly => Some(format!("weekly:{}", weekly_reset_at_ms(now_ms))),
        ChecklistPeriod::Tenet => Some(format!("tenet:{}", tenet_reset_at_ms(now_ms))),
        ChecklistPeriod::Coda => Some(format!("coda:{}", coda_reset_at_ms(now_ms))),
        ChecklistPeriod::Sortie => {
            expiry_window_key("sortie", world.sortie.as_ref().map(|s| s.expiry_ms))
        }
        ChecklistPeriod::Archon => {
            expiry_window_key("archon", world.archon_hunt.as_ref().map(|a| a.expiry_ms))
        }
        ChecklistPeriod::SteelPath => {
            expiry_window_key("steelPath", Some(world.steel_path_expiry_ms))
        }
        ChecklistPeriod::Descendia => {
            expiry_window_key("descendia", world.descents.as_ref().map(|d| d.expiry_ms))
        }
        ChecklistPeriod::Calendar1999 => expiry_window_key(
            "calendar1999",
            world.calendar_season.as_ref().map(|c| c.expiry_ms),
        ),
        // Baro and Varzia key off ACTIVATION so ticks carry across "arriving" -> "here".
        ChecklistPeriod::Baro => {
            expiry_window_key("baro", world.baro.as_ref().map(|b| b.activation_ms))
        }
        ChecklistPeriod::Varzia => {
            expiry_window_key("varzia", world.varzia.as_ref().map(|v| v.activation_ms))
        }
        ChecklistPeriod::Darvo => {
            expiry_window_key("darvo", world.darvo.as_ref().map(|d| d.expiry_ms))
        }
    }
}

fn key_expiry_ms(key: &str) -> Option<u64> {
    if key.starts_with("baro:") || key.starts_with("varzia:") {
        return None;
    }
    let (_, rest) = key.split_once(':')?;
    rest.parse::<u64>().ok()
}

fn is_dynamic_task_id(id: &str) -> bool {
    id.starts_with("nw:") || id.starts_with("alert:")
}

impl DailiesTrackerState {
    /// Manual count for a task in its current Reset Window (returns 0 on rollover).
    pub fn manual_count(&self, id: &str, window_key: Option<&str>, now_ms: u64) -> u32 {
        let Some(entry) = self.progress.get(id) else {
            return 0;
        };
        if let Some(wk) = window_key {
            return if entry.key == wk { entry.count } else { 0 };
        }
        // Offline / unknown live window: expire entries whose own window closed, keep undateable ones.
        if let Some(exp) = key_expiry_ms(&entry.key)
            && exp <= now_ms
        {
            return 0;
        }
        entry.count
    }

    pub fn set_count(&mut self, id: &str, window_key: Option<&str>, count: u32) {
        let key = window_key
            .map(ToOwned::to_owned)
            .or_else(|| self.progress.get(id).map(|e| e.key.clone()))
            .unwrap_or_default();
        let clamped = count.min(MAX_TASK_TARGET);
        self.progress.insert(
            id.to_owned(),
            ChecklistEntry {
                key,
                count: clamped,
            },
        );
    }

    pub fn toggle_hidden(&mut self, id: &str) {
        if !self.hidden.remove(id) {
            self.hidden.insert(id.to_owned());
        }
    }

    pub fn toggle_collapsed(&mut self, section: &str) {
        if !self.collapsed.remove(section) {
            self.collapsed.insert(section.to_owned());
        }
    }

    pub fn set_period(&mut self, id: &str, period: ChecklistUserPeriod) {
        for task in &mut self.custom {
            if task.id == id {
                task.period = period;
            }
        }
        self.periods.insert(id.to_owned(), period);
    }

    pub fn set_target(&mut self, id: &str, target: u32) {
        let clamped = target.clamp(1, MAX_TASK_TARGET);
        for task in &mut self.custom {
            if task.id == id {
                task.target = clamped;
            }
        }
    }

    pub fn add_custom(&mut self, label: &str, period: ChecklistUserPeriod) -> bool {
        let trimmed: String = label.trim().chars().take(MAX_CUSTOM_LABEL_LEN).collect();
        if trimmed.is_empty() || self.custom.len() >= MAX_CUSTOM_TASKS {
            return false;
        }
        self.seq = self.seq.saturating_add(1);
        self.custom.push(CustomChecklistTask {
            id: format!("custom:{}", self.seq),
            label: trimmed,
            period,
            target: 1,
        });
        true
    }

    pub fn remove_custom(&mut self, id: &str) -> bool {
        let before = self.custom.len();
        self.custom.retain(|t| t.id != id);
        if self.custom.len() == before {
            return false;
        }
        self.progress.remove(id);
        self.periods.remove(id);
        self.hidden.remove(id);
        true
    }

    pub fn reset_customization(&mut self) {
        self.hidden.clear();
        self.periods.clear();
    }

    /// Prune expired/rotated Nightwave (`nw:*`) and Alert (`alert:*`) progress rows when a live World State is present.
    pub fn prune_dynamic_progress(&mut self, live_ids: &BTreeSet<String>) -> bool {
        let before = self.progress.len();
        self.progress
            .retain(|id, _| !is_dynamic_task_id(id) || live_ids.contains(id));
        self.progress.len() != before
    }

    /// Effective period for a built-in task after applying user overrides (only Daily/Weekly are overrideable).
    pub fn effective_builtin_period(&self, def: &BuiltinTaskDef) -> ChecklistPeriod {
        if matches!(def.period, ChecklistPeriod::Daily | ChecklistPeriod::Weekly)
            && let Some(&ov) = self.periods.get(def.id)
        {
            return ov.into();
        }
        def.period
    }

    /// Effective section group for a built-in task.
    pub fn effective_builtin_group(&self, def: &BuiltinTaskDef) -> ChecklistGroup {
        if let Some(g) = def.group_override {
            return g;
        }
        group_for_period(self.effective_builtin_period(def))
    }
}

/// Inventory-derived completion or informational progress for a single Checklist Task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoTaskProgress {
    /// Provably completed runs (`>= target` locks checkbox done; floors stepper decrements).
    pub count: u32,
    /// Optional informational subtitle (e.g. `"12,500 standing left"`, `"2/4 scans"`, `"Score: 25"`).
    pub detail: Option<String>,
    /// Optional partial progress `(current, required)` for Nightwave acts.
    pub progress: Option<(u32, u32)>,
}

/// Complete inventory-derived auto-tracking snapshot computed from the raw DE Inventory Baseline.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoDailiesSnapshot {
    pub has_inventory: bool,
    pub tasks: BTreeMap<String, AutoTaskProgress>,
    pub nightwave_season_standing: Option<i64>,
}

/// Pure auto-completion evaluator reading raw DE Inventory JSON against live World State.
///
/// Rules strictly **add** provable completion and never produce false positives:
/// - **Auto-completes (10)**: Sortie (`LastSortieReward`), Archon Hunt (`LastLiteSortieReward`),
///   Steel Path Incursions (`PeriodicMissionCompletions: HardDaily*`), Syndicate standing cap
///   (`DailyAffiliation == 0`), Daily Focus cap (`DailyFocus == 0`), Netracells
///   (`EntratiVaultCountLastPeriod`), Kahl (`KahlSyndicate.WeeklyMissions`), Help Clem (`GetClem`),
///   Ayatan Hunt (`TreasureHunt*`), and Alerts (`CompletedAlerts`).
/// - **Informational only**: Simaris scan progress (no date on accepted task), Deep/Temporal
///   Archimedea score (doesn't prove all reward tiers claimed), and Nightwave partial progress
///   (`SeasonChallengeHistory` logs instantiated acts, not completions; `ChallengeProgress` zeroes
///   on completion).
pub fn evaluate_auto_dailies(
    raw_inv: Option<&Value>,
    freshness_ms: Option<u64>,
    world: &WorldStateSnapshot,
    now_ms: u64,
) -> AutoDailiesSnapshot {
    let Some(root) = raw_inv else {
        return AutoDailiesSnapshot::default();
    };
    let unwrapped = unwrap_inventory_envelope_ref(root, 0);
    let Some(inv) = unwrapped.as_object() else {
        return AutoDailiesSnapshot::default();
    };

    let mut tasks: BTreeMap<String, AutoTaskProgress> = BTreeMap::new();

    // 1. Sortie (`LastSortieReward[].SortieId.$oid == world.sortie.id`).
    if let Some(sortie) = world.sortie.as_ref()
        && !sortie.id.is_empty()
        && reward_matches_sortie(inv.get("LastSortieReward"), &sortie.id)
    {
        tasks.insert(
            "sortie".to_owned(),
            AutoTaskProgress {
                count: 1,
                detail: None,
                progress: None,
            },
        );
    }

    // 2. Archon Hunt (`LastLiteSortieReward[].SortieId.$oid == world.archon_hunt.id`).
    if let Some(hunt) = world.archon_hunt.as_ref()
        && !hunt.id.is_empty()
        && reward_matches_sortie(inv.get("LastLiteSortieReward"), &hunt.id)
    {
        tasks.insert(
            "archonHunt".to_owned(),
            AutoTaskProgress {
                count: 1,
                detail: None,
                progress: None,
            },
        );
    }

    // 3. Netracells (`EntratiVaultCountLastPeriod` guarded by `EntratiVaultCountResetDate > now`).
    if let Some(count) = netracell_count(inv, now_ms) {
        tasks.insert(
            "netracells".to_owned(),
            AutoTaskProgress {
                count,
                detail: None,
                progress: None,
            },
        );
    }

    // 4. Deep & Temporal Archimedea conquest scores (informational only; shares netracell reset).
    if let Some(deep) = conquest_score(inv, "EntratiLabConquestCacheScoreMission", now_ms) {
        tasks.insert("deepArchimedea".to_owned(), deep);
    }
    if let Some(temporal) = conquest_score(inv, "EchoesHexConquestCacheScoreMission", now_ms) {
        tasks.insert("temporalArchimedea".to_owned(), temporal);
    }

    let day_start_ms = daily_reset_at_ms(now_ms).saturating_sub(MS_PER_DAY);
    let week_start_ms = weekly_reset_at_ms(now_ms).saturating_sub(MS_PER_WEEK);

    // 5. Timeless point-in-time daily fields guarded by inventory freshness >= today's UTC reset.
    if freshness_ms.is_some_and(|ts| ts >= day_start_ms) {
        if let Some(simaris) = simaris_task(inv) {
            tasks.insert("simaris".to_owned(), simaris);
        }
        if let Some(standing) = remaining_pool(inv, "DailyAffiliation", "standing left") {
            tasks.insert("syndicateStanding".to_owned(), standing);
        }
        if let Some(focus) = remaining_pool(inv, "DailyFocus", "focus left") {
            tasks.insert("dailyFocus".to_owned(), focus);
        }
    }

    // 6. PeriodicMissionCompletions: Help Clem, Maroo Ayatan Hunt, Steel Path Incursions (0/5).
    if periodic_missions_since(inv, "GetClem", week_start_ms) > 0 {
        tasks.insert(
            "clem".to_owned(),
            AutoTaskProgress {
                count: 1,
                detail: None,
                progress: None,
            },
        );
    }
    if periodic_missions_since(inv, "TreasureHunt", week_start_ms) > 0 {
        tasks.insert(
            "ayatanHunt".to_owned(),
            AutoTaskProgress {
                count: 1,
                detail: None,
                progress: None,
            },
        );
    }
    let incursions = periodic_missions_since(inv, "HardDaily", day_start_ms);
    if incursions > 0 {
        tasks.insert(
            "spIncursions".to_owned(),
            AutoTaskProgress {
                count: incursions.min(5),
                detail: None,
                progress: None,
            },
        );
    }

    // 7. Break Narmer (Kahl's Garrison WeeklyMissions).
    if kahl_done(inv, now_ms) {
        tasks.insert(
            "kahl".to_owned(),
            AutoTaskProgress {
                count: 1,
                detail: None,
                progress: None,
            },
        );
    }

    // 8. Completed Alerts (`CompletedAlerts` OID array matching active `world.alerts`).
    if !world.alerts.is_empty() {
        let completed_alerts = extract_completed_alert_ids(inv.get("CompletedAlerts"));
        if !completed_alerts.is_empty() {
            for alert in &world.alerts {
                if !alert.id.is_empty() && completed_alerts.contains(alert.id.as_str()) {
                    tasks.insert(
                        format!("alert:{}", alert.id),
                        AutoTaskProgress {
                            count: 1,
                            detail: None,
                            progress: None,
                        },
                    );
                }
            }
        }
    }

    // 9. Nightwave partial progress (never auto-ticks).
    let mut nightwave_season_standing = None;
    if let Some(nw) = world.nightwave.as_ref() {
        if !nw.affiliation_tag.is_empty() {
            nightwave_season_standing = find_affiliation_standing(inv, &nw.affiliation_tag);
        }
        evaluate_nightwave_progress(inv, &nw.active_acts, &mut tasks);
    }

    AutoDailiesSnapshot {
        has_inventory: true,
        tasks,
        nightwave_season_standing,
    }
}

/// Filter 1999 Calendar days to upcoming UTC day-of-year slots (capped at 15 days).
pub fn upcoming_calendar_days(days: &[CalendarDay], now_ms: u64) -> Vec<CalendarDay> {
    if days.is_empty() {
        return Vec::new();
    }
    let today = utc_day_of_year(now_ms);
    let upcoming: Vec<CalendarDay> = days
        .iter()
        .filter(|d| d.day >= today)
        .take(CALENDAR_UPCOMING_DAY_CAP)
        .cloned()
        .collect();
    if upcoming.is_empty() {
        days.iter()
            .take(CALENDAR_UPCOMING_DAY_CAP)
            .cloned()
            .collect()
    } else {
        upcoming
    }
}

/// Compute 1-based UTC day of year (`1..=366`) from epoch milliseconds (pure civil date math).
pub fn utc_day_of_year(now_ms: u64) -> u32 {
    const CUM_MONTH_DAYS: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    // Howard Hinnant's civil_from_days algorithm (zero external crate deps).
    let z = (now_ms / MS_PER_DAY) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365] starting March 1
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let leap_add = u32::from(is_leap && m > 2);
    CUM_MONTH_DAYS[(m - 1) as usize] + leap_add + d as u32
}

fn unwrap_inventory_envelope_ref(val: &Value, depth: usize) -> &Value {
    const KEYS: &[&str] = &[
        "InventoryJson",
        "inventoryJson",
        "inventory_json",
        "payload",
        "data",
    ];
    if depth >= 6 {
        return val;
    }
    if let Some(obj) = val.as_object() {
        for key in KEYS {
            if let Some(inner) = obj.get(*key)
                && inner.is_object()
            {
                return unwrap_inventory_envelope_ref(inner, depth + 1);
            }
        }
    }
    val
}

fn de_date_ms(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    let date = v.get("$date").unwrap_or(v);
    if let Some(n) = extract_finite_i64(date)
        && n > 0
    {
        return Some(n as u64);
    }
    if let Some(obj) = date.as_object() {
        for (k, inner) in obj {
            if k.starts_with("$number")
                && let Some(n) = extract_finite_i64(inner)
                && n > 0
            {
                return Some(n as u64);
            }
        }
    }
    None
}

fn extract_finite_i64(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    if let Some(n) = v.as_u64() {
        return i64::try_from(n).ok();
    }
    if let Some(f) = v.as_f64()
        && f.is_finite()
    {
        return Some(f.trunc() as i64);
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<i64>().ok();
    }
    if let Some(obj) = v.as_object() {
        for (k, inner) in obj {
            if k.starts_with("$number")
                && let Some(n) = extract_finite_i64(inner)
            {
                return Some(n);
            }
        }
    }
    None
}

fn oid_of(val: Option<&Value>) -> Option<&str> {
    let v = val?;
    if let Some(s) = v.as_str()
        && !s.is_empty()
    {
        return Some(s);
    }
    v.get("$oid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn reward_matches_sortie(rewards: Option<&Value>, active_id: &str) -> bool {
    let Some(arr) = rewards.and_then(Value::as_array) else {
        return false;
    };
    arr.iter()
        .any(|entry| oid_of(entry.get("SortieId")) == Some(active_id))
}

fn periodic_missions_since(
    inv: &serde_json::Map<String, Value>,
    tag_prefix: &str,
    period_start_ms: u64,
) -> u32 {
    let Some(arr) = inv
        .get("PeriodicMissionCompletions")
        .and_then(Value::as_array)
    else {
        return 0;
    };
    let mut count = 0u32;
    for entry in arr {
        let Some(tag) = entry.get("tag").and_then(Value::as_str) else {
            continue;
        };
        if !tag.starts_with(tag_prefix) {
            continue;
        }
        if let Some(ms) = de_date_ms(entry.get("date"))
            && ms >= period_start_ms
        {
            count = count.saturating_add(1);
        }
    }
    count
}

fn kahl_done(inv: &serde_json::Map<String, Value>, now_ms: u64) -> bool {
    let Some(affs) = inv.get("Affiliations").and_then(Value::as_array) else {
        return false;
    };
    let Some(kahl) = affs
        .iter()
        .find(|e| e.get("Tag").and_then(Value::as_str) == Some("KahlSyndicate"))
    else {
        return false;
    };
    let current_week = (now_ms as i64 - KAHL_EPOCH_MS).div_euclid(MS_PER_WEEK as i64);
    kahl.get("WeeklyMissions")
        .and_then(Value::as_array)
        .is_some_and(|missions| {
            missions.iter().any(|m| {
                extract_finite_i64(m.get("WeekCount").unwrap_or(&Value::Null)) == Some(current_week)
                    && m.get("CompletedMission").and_then(Value::as_bool) == Some(true)
            })
        })
}

fn netracell_count(inv: &serde_json::Map<String, Value>, now_ms: u64) -> Option<u32> {
    let count = extract_finite_i64(inv.get("EntratiVaultCountLastPeriod")?)?;
    let reset_ms = de_date_ms(inv.get("EntratiVaultCountResetDate"))?;
    if reset_ms > now_ms {
        Some(count.clamp(0, 5) as u32)
    } else {
        Some(0)
    }
}

fn conquest_score(
    inv: &serde_json::Map<String, Value>,
    field: &str,
    now_ms: u64,
) -> Option<AutoTaskProgress> {
    let score = extract_finite_i64(inv.get(field)?)?;
    if score <= 0 {
        return None;
    }
    let reset_ms = de_date_ms(inv.get("EntratiVaultCountResetDate"))?;
    if reset_ms <= now_ms {
        return None;
    }
    Some(AutoTaskProgress {
        count: 0,
        detail: Some(format!("Score: {score}")),
        progress: None,
    })
}

fn remaining_pool(
    inv: &serde_json::Map<String, Value>,
    field: &str,
    suffix: &str,
) -> Option<AutoTaskProgress> {
    let remaining = extract_finite_i64(inv.get(field)?)?;
    if remaining < 0 {
        return None;
    }
    if remaining == 0 {
        Some(AutoTaskProgress {
            count: 1,
            detail: None,
            progress: None,
        })
    } else {
        Some(AutoTaskProgress {
            count: 0,
            detail: Some(format!("{} {suffix}", format_commas(remaining))),
            progress: None,
        })
    }
}

fn simaris_task(inv: &serde_json::Map<String, Value>) -> Option<AutoTaskProgress> {
    let info = inv.get("LibraryActiveDailyTaskInfo")?.as_object()?;
    let scans = extract_finite_i64(info.get("Scans")?)?;
    let required = extract_finite_i64(info.get("ScansRequired")?)?;
    if required <= 0 || scans < 0 {
        return None;
    }
    Some(AutoTaskProgress {
        count: 0,
        detail: Some(format!("{}/{required} scans", scans.min(required))),
        progress: None,
    })
}

fn extract_completed_alert_ids(val: Option<&Value>) -> BTreeSet<&str> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return BTreeSet::new();
    };
    arr.iter().filter_map(|e| oid_of(Some(e))).collect()
}

fn find_affiliation_standing(inv: &serde_json::Map<String, Value>, tag: &str) -> Option<i64> {
    let affs = inv.get("Affiliations")?.as_array()?;
    for entry in affs {
        if entry.get("Tag").and_then(Value::as_str) == Some(tag) {
            return extract_finite_i64(entry.get("Standing")?);
        }
    }
    None
}

fn evaluate_nightwave_progress(
    inv: &serde_json::Map<String, Value>,
    acts: &[crate::world::NightwaveAct],
    out: &mut BTreeMap<String, AutoTaskProgress>,
) {
    if acts.is_empty() {
        return;
    }
    let mut by_name: BTreeMap<&str, u32> = BTreeMap::new();
    if let Some(arr) = inv.get("ChallengeProgress").and_then(Value::as_array) {
        for entry in arr {
            if let Some(name) = entry.get("Name").and_then(Value::as_str)
                && let Some(prog) = entry.get("Progress").and_then(extract_finite_i64)
                && prog >= 0
            {
                by_name.insert(name, prog as u32);
            }
        }
    }
    for act in acts {
        if act.id.is_empty() {
            continue;
        }
        let progress = if act.required_count > 1 && !act.challenge_name.is_empty() {
            by_name
                .get(act.challenge_name.as_str())
                .copied()
                .filter(|&p| p > 0 && p < act.required_count)
                .map(|p| (p, act.required_count))
        } else {
            None
        };
        out.insert(
            format!("nw:{}", act.id),
            AutoTaskProgress {
                count: 0,
                detail: None,
                progress,
            },
        );
    }
}

fn format_commas(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = s.len();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::world::{ArchonHunt, NightwaveAct, NightwaveState, SortieInfo, WorldAlert};

    // 2026-08-24T12:00:00Z (Monday)
    const NOW: u64 = 1_787_572_800_000;
    const FUTURE: u64 = 1_788_134_400_000; // 2026-08-31T00:00:00Z
    const PAST: u64 = 1_786_924_800_000; // 2026-08-17T00:00:00Z
    const FRESH: u64 = 1_787_551_200_000; // 2026-08-24T06:00:00Z (after daily reset)
    const STALE: u64 = 1_787_526_000_000; // 2026-08-23T23:00:00Z (before daily reset)

    fn de_date(ms: u64) -> Value {
        json!({ "$date": { "$numberLong": ms.to_string() } })
    }

    #[test]
    fn auto_completes_sortie_archon_alerts_and_periodic_missions() {
        let mut world = crate::world::offline_world_state(NOW);
        world.sortie = Some(SortieInfo {
            id: "sortie_oid_1".into(),
            boss: "Infalad".into(),
            faction: "Infested".into(),
            activation_ms: NOW - 3_600_000,
            expiry_ms: NOW + 3_600_000,
            missions: vec![],
        });
        world.archon_hunt = Some(ArchonHunt {
            id: "archon_oid_1".into(),
            boss: "Boreal".into(),
            shard_color: "Azure".into(),
            activation_ms: NOW - 3_600_000,
            expiry_ms: FUTURE,
            missions: vec![],
        });
        world.alerts = vec![
            WorldAlert {
                id: "alert_done".into(),
                activation_ms: NOW - 1000,
                expiry_ms: FUTURE,
                node: "Cambria (Earth)".into(),
                mission: "Defense".into(),
                faction: "Grineer".into(),
                min_level: 10,
                max_level: 15,
                credits: 10_000,
                items: vec![],
            },
            WorldAlert {
                id: "alert_open".into(),
                activation_ms: NOW - 1000,
                expiry_ms: FUTURE,
                node: "Gaia (Earth)".into(),
                mission: "Interception".into(),
                faction: "Grineer".into(),
                min_level: 10,
                max_level: 15,
                credits: 10_000,
                items: vec![],
            },
        ];

        let kahl_week = (NOW as i64 - KAHL_EPOCH_MS).div_euclid(MS_PER_WEEK as i64);
        let inv = json!({
            "LastSortieReward": [{ "SortieId": { "$oid": "sortie_oid_1" } }],
            "LastLiteSortieReward": [{ "SortieId": { "$oid": "archon_oid_1" } }],
            "EntratiVaultCountLastPeriod": 3,
            "EntratiVaultCountResetDate": de_date(FUTURE),
            "EntratiLabConquestCacheScoreMission": 25,
            "EchoesHexConquestCacheScoreMission": 0,
            "DailyAffiliation": 0,
            "DailyFocus": 125_000,
            "LibraryActiveDailyTaskInfo": { "Scans": 2, "ScansRequired": 4 },
            "PeriodicMissionCompletions": [
                { "tag": "GetClem", "date": de_date(FRESH) },
                { "tag": "TreasureHuntC", "date": de_date(FRESH) },
                { "tag": "HardDaily1", "date": de_date(FRESH) },
                { "tag": "HardDaily2", "date": de_date(FRESH) },
                { "tag": "HardDaily3", "date": de_date(STALE) }
            ],
            "Affiliations": [
                { "Tag": "KahlSyndicate", "WeeklyMissions": [{ "WeekCount": kahl_week, "CompletedMission": true }] }
            ],
            "CompletedAlerts": ["alert_done"]
        });

        let auto = evaluate_auto_dailies(Some(&inv), Some(FRESH), &world, NOW);
        assert!(auto.has_inventory);
        assert_eq!(auto.tasks["sortie"].count, 1);
        assert_eq!(auto.tasks["archonHunt"].count, 1);
        assert_eq!(auto.tasks["netracells"].count, 3);
        assert_eq!(auto.tasks["deepArchimedea"].count, 0);
        assert_eq!(
            auto.tasks["deepArchimedea"].detail.as_deref(),
            Some("Score: 25")
        );
        assert!(!auto.tasks.contains_key("temporalArchimedea"));
        assert_eq!(auto.tasks["syndicateStanding"].count, 1);
        assert_eq!(auto.tasks["dailyFocus"].count, 0);
        assert_eq!(
            auto.tasks["dailyFocus"].detail.as_deref(),
            Some("125,000 focus left")
        );
        assert_eq!(auto.tasks["simaris"].count, 0);
        assert_eq!(auto.tasks["simaris"].detail.as_deref(), Some("2/4 scans"));
        assert_eq!(auto.tasks["clem"].count, 1);
        assert_eq!(auto.tasks["ayatanHunt"].count, 1);
        assert_eq!(auto.tasks["spIncursions"].count, 2); // STALE one excluded
        assert_eq!(auto.tasks["kahl"].count, 1);
        assert_eq!(auto.tasks["alert:alert_done"].count, 1);
        assert!(!auto.tasks.contains_key("alert:alert_open"));
    }

    #[test]
    fn stale_freshness_suppresses_timeless_daily_caps_and_stale_netracells_reset() {
        let world = crate::world::offline_world_state(NOW);
        let inv = json!({
            "DailyAffiliation": 0,
            "DailyFocus": 0,
            "LibraryActiveDailyTaskInfo": { "Scans": 4, "ScansRequired": 4 },
            "EntratiVaultCountLastPeriod": 4,
            "EntratiVaultCountResetDate": de_date(PAST),
            "EntratiLabConquestCacheScoreMission": 30
        });
        let auto = evaluate_auto_dailies(Some(&inv), Some(STALE), &world, NOW);
        assert!(!auto.tasks.contains_key("syndicateStanding"));
        assert!(!auto.tasks.contains_key("dailyFocus"));
        assert!(!auto.tasks.contains_key("simaris"));
        assert_eq!(auto.tasks["netracells"].count, 0);
        assert!(!auto.tasks.contains_key("deepArchimedea"));
    }

    #[test]
    fn nightwave_tracks_partial_progress_and_season_standing_without_auto_ticking() {
        let mut world = crate::world::offline_world_state(NOW);
        world.nightwave = Some(NightwaveState {
            season: 18,
            phase: 0,
            affiliation_tag: "RadioLegionIntermission18Syndicate".into(),
            activation_ms: PAST,
            expiry_ms: FUTURE,
            active_acts: vec![
                NightwaveAct {
                    id: "act1".into(),
                    challenge_name: "SeasonWeeklyKillEximus".into(),
                    title: "Eximus Eliminator".into(),
                    description: "Kill 30 Eximus.".into(),
                    standing: 4_500,
                    required_count: 30,
                    is_daily: false,
                    is_elite: false,
                    activation_ms: PAST,
                    expiry_ms: FUTURE,
                },
                NightwaveAct {
                    id: "act2".into(),
                    challenge_name: "SeasonDailyPickUpMods".into(),
                    title: "Collector".into(),
                    description: "Pick up 8 Mods.".into(),
                    standing: 1_000,
                    required_count: 8,
                    is_daily: true,
                    is_elite: false,
                    activation_ms: PAST,
                    expiry_ms: FUTURE,
                },
            ],
            cred_offerings: vec![],
        });
        let inv = json!({
            "Affiliations": [{ "Tag": "RadioLegionIntermission18Syndicate", "Standing": 80_000 }],
            "ChallengeProgress": [
                { "Name": "SeasonWeeklyKillEximus", "Progress": 12 },
                { "Name": "SeasonDailyPickUpMods", "Progress": 8 }
            ]
        });
        let auto = evaluate_auto_dailies(Some(&inv), Some(FRESH), &world, NOW);
        assert_eq!(auto.nightwave_season_standing, Some(80_000));
        assert_eq!(auto.tasks["nw:act1"].count, 0);
        assert_eq!(auto.tasks["nw:act1"].progress, Some((12, 30)));
        // At/above required count is unreliable (recurring acts keep old counters) -> no progress pill.
        assert_eq!(auto.tasks["nw:act2"].count, 0);
        assert_eq!(auto.tasks["nw:act2"].progress, None);
    }

    #[test]
    fn tracker_state_rollover_custom_tasks_and_dynamic_pruning_work() {
        let mut st = DailiesTrackerState::default();
        assert!(st.add_custom("Craft Forma", ChecklistUserPeriod::Daily));
        assert_eq!(st.custom.len(), 1);
        let id = st.custom[0].id.clone();
        st.set_target(&id, 3);
        st.set_count(&id, Some("daily:1000"), 2);
        assert_eq!(st.manual_count(&id, Some("daily:1000"), 500), 2);
        // Window rolled over -> 0.
        assert_eq!(st.manual_count(&id, Some("daily:2000"), 1500), 0);
        // Offline expired window -> 0.
        assert_eq!(st.manual_count(&id, None, 1500), 0);

        st.set_count("nw:old", Some("nw:1000"), 1);
        st.set_count("nw:live", Some("nw:2000"), 1);
        let live: BTreeSet<String> = ["nw:live".to_owned()].into_iter().collect();
        assert!(st.prune_dynamic_progress(&live));
        assert!(!st.progress.contains_key("nw:old"));
        assert!(st.progress.contains_key("nw:live"));
    }

    #[test]
    fn utc_day_of_year_computes_known_dates() {
        // 2026-01-01T00:00:00Z
        assert_eq!(utc_day_of_year(1_767_225_600_000), 1);
        // 2024-03-01T00:00:00Z (leap year -> 31 + 29 + 1 = 61)
        assert_eq!(utc_day_of_year(1_709_251_200_000), 61);
        // 2026-08-24T12:00:00Z (31+28+31+30+31+30+31+24 = 236)
        assert_eq!(utc_day_of_year(NOW), 236);
    }
}
