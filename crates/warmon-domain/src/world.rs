//! Pure-math World State timers, live World State snapshot types, and Baro visit analytics.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{BaroVisit, InternalPath};

const MS_PER_SEC: u64 = 1_000;
const MS_PER_MIN: u64 = 60 * MS_PER_SEC;
const MS_PER_HOUR: u64 = 60 * MS_PER_MIN;
const MS_PER_DAY: u64 = 24 * MS_PER_HOUR;
const MS_PER_WEEK: u64 = 7 * MS_PER_DAY;

/// Steel Path Honors 8-week rotation starting from known UTC epoch anchor (Monday 2020-11-16 00:00 UTC).
pub const STEEL_PATH_HONORS_ROTATION: [&str; 8] = [
    "Umbra Forma Blueprint",
    "50,000 Kuva",
    "Kitgun Riven Mod",
    "3x Forma",
    "Zaw Riven Mod",
    "30,000 Endo",
    "Rifle Riven Mod",
    "Shotgun Riven Mod",
];

/// Steel Essence cost matching `STEEL_PATH_HONORS_ROTATION`.
pub const STEEL_PATH_HONORS_COSTS: [u32; 8] = [150, 55, 75, 75, 75, 150, 75, 75];

/// Ergo Glast always sells all five Tenet melee weapons; the 4-day rotation rerolls elements.
pub const TENET_MELEE_STOCK: [&str; 5] = [
    "Tenet Agendus",
    "Tenet Exec",
    "Tenet Ferrox",
    "Tenet Grigori",
    "Tenet Livia",
];

/// Eleanor Coda weapon Batch A (even 4-day periods).
pub const CODA_BATCH_A: [&str; 7] = [
    "Coda Hema",
    "Coda Sporothrix",
    "Coda Catabolyst",
    "Coda Pox",
    "Dual Coda Torxica",
    "Coda Mire",
    "Coda Motovore",
];

/// Eleanor Coda weapon Batch B (odd 4-day periods).
pub const CODA_BATCH_B: [&str; 7] = [
    "Coda Bassocyst",
    "Coda Bubonico",
    "Coda Synapse",
    "Coda Tysis",
    "Coda Caustacyst",
    "Coda Hirudo",
    "Coda Pathocyst",
];

/// Duviri Mood 2-hour 5-spiral cycle.
pub const DUVIRI_SPIRALS: [&str; 5] = ["Joy", "Anger", "Envy", "Sorrow", "Fear"];

const CETUS_PERIOD_MS: u64 = 150 * MS_PER_MIN;
const CETUS_DAY_MS: u64 = 100 * MS_PER_MIN;
const CETUS_NIGHT_MS: u64 = 50 * MS_PER_MIN;

/// Normalized planetary / open-world cycle snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanetaryCycle {
    pub id: String,
    pub label: String,
    pub state: String,
    pub next_state: String,
    pub expiry_ms: u64,
    pub is_day_or_warm: bool,
}

impl PlanetaryCycle {
    /// Return this cycle projected to `now_ms` if its stored `expiry_ms` has already passed,
    /// so UI countdown cards transition immediately on the boundary even before the next poll.
    pub fn projected_at(&self, now_ms: u64) -> Self {
        if self.expiry_ms == 0 || now_ms < self.expiry_ms {
            return self.clone();
        }
        match self.id.as_str() {
            "earth" => {
                let bounty_expiry_ms = if self.is_day_or_warm {
                    self.expiry_ms.saturating_add(CETUS_NIGHT_MS)
                } else {
                    self.expiry_ms
                };
                let mut cyc = cetus_cycle_from_bounty_expiry(bounty_expiry_ms, now_ms);
                "earth".clone_into(&mut cyc.id);
                "Earth".clone_into(&mut cyc.label);
                cyc
            }
            "vallis" => orb_vallis_cycle(now_ms),
            "duviri" => duviri_mood_cycle(now_ms),
            "cetus" => {
                let bounty_expiry_ms = if self.is_day_or_warm {
                    self.expiry_ms.saturating_add(CETUS_NIGHT_MS)
                } else {
                    self.expiry_ms
                };
                cetus_cycle_from_bounty_expiry(bounty_expiry_ms, now_ms)
            }
            "cambion" => {
                let bounty_expiry_ms = if self.is_day_or_warm {
                    self.expiry_ms.saturating_add(CETUS_NIGHT_MS)
                } else {
                    self.expiry_ms
                };
                cambion_drift_from_cetus(&cetus_cycle_from_bounty_expiry(bounty_expiry_ms, now_ms))
            }
            _ => self.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoidFissure {
    pub id: String,
    pub node: String,
    pub planet: String,
    pub mission_type: String,
    pub faction: String,
    pub tier: String,
    pub steel_path: bool,
    pub is_storm: bool,
    pub activation_ms: u64,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Invasion {
    pub id: String,
    pub node: String,
    pub planet: String,
    pub description: String,
    pub attacker_faction: String,
    pub defender_faction: String,
    pub attacker_reward: Option<String>,
    pub defender_reward: Option<String>,
    pub completion_pct: f64,
    pub vs_infested: bool,
    pub high_value: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DarvoDeal {
    pub item_name: String,
    pub internal_path: Option<InternalPath>,
    pub original_price: i64,
    pub sale_price: i64,
    pub discount_pct: i32,
    pub total_stock: i64,
    pub sold: i64,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightwaveAct {
    pub id: String,
    /// DE challenge path tail (e.g. `SeasonDailyAimGlide`) used to join `ChallengeProgress`.
    #[serde(default)]
    pub challenge_name: String,
    pub title: String,
    pub description: String,
    pub standing: i64,
    #[serde(default)]
    pub required_count: u32,
    pub is_daily: bool,
    pub is_elite: bool,
    #[serde(default)]
    pub activation_ms: u64,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightwaveState {
    pub season: i32,
    pub phase: i32,
    #[serde(default)]
    pub affiliation_tag: String,
    #[serde(default)]
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub active_acts: Vec<NightwaveAct>,
    pub cred_offerings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaroLiveItem {
    pub internal_path: InternalPath,
    pub item_name: String,
    pub ducats: i32,
    pub credits: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaroLiveState {
    pub active: bool,
    pub location: String,
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub inventory: Vec<BaroLiveItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VendorWeaponOffering {
    pub weapon_name: String,
    pub element: String,
    pub bonus_pct: i32,
    pub vendor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyndicateBounty {
    pub syndicate: String,
    pub tier: String,
    pub reward_pool: Vec<String>,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircuitRotation {
    pub normal_warframes: Vec<String>,
    pub steel_path_incarnons: Vec<String>,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchonHunt {
    /// World State Mongo `$oid`; inventory's `LastLiteSortieReward` joins on this ID.
    #[serde(default)]
    pub id: String,
    pub boss: String,
    pub shard_color: String,
    #[serde(default)]
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub missions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortieInfo {
    /// World State Mongo `$oid`; inventory's `LastSortieReward` joins on this ID.
    #[serde(default)]
    pub id: String,
    pub boss: String,
    pub faction: String,
    #[serde(default)]
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub missions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertReward {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldAlert {
    pub id: String,
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub node: String,
    pub mission: String,
    pub faction: String,
    pub min_level: u32,
    pub max_level: u32,
    pub credits: i64,
    pub items: Vec<AlertReward>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldWindow {
    pub activation_ms: u64,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarEventKind {
    Challenge,
    Reward,
    Upgrade,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub kind: CalendarEventKind,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub internal_path: Option<InternalPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarDay {
    pub day: u32,
    pub events: Vec<CalendarEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarSeason {
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub season: String,
    #[serde(default)]
    pub days: Vec<CalendarDay>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VarziaOfferItem {
    pub internal_path: InternalPath,
    pub item_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VarziaLiveState {
    pub active: bool,
    pub location: String,
    pub activation_ms: u64,
    pub expiry_ms: u64,
    pub inventory: Vec<VarziaOfferItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResurgenceState {
    pub featured_primes: Vec<String>,
    pub active_relics: Vec<String>,
    pub expiry_ms: u64,
}

/// Unified World State snapshot combining DE WorldState, fallback sections, Wiki raw, and pure math.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldStateSnapshot {
    pub fetched_at_ms: u64,
    pub source: String,
    pub cycles: Vec<PlanetaryCycle>,
    pub fissures: Vec<VoidFissure>,
    pub invasions: Vec<Invasion>,
    #[serde(default)]
    pub alerts: Vec<WorldAlert>,
    pub darvo: Option<DarvoDeal>,
    pub nightwave: Option<NightwaveState>,
    pub baro: Option<BaroLiveState>,
    #[serde(default)]
    pub varzia: Option<VarziaLiveState>,
    pub vendor_weapons: Vec<VendorWeaponOffering>,
    pub bounties: Vec<SyndicateBounty>,
    pub circuit: Option<CircuitRotation>,
    pub archon_hunt: Option<ArchonHunt>,
    pub sortie: Option<SortieInfo>,
    #[serde(default)]
    pub descents: Option<WorldWindow>,
    #[serde(default)]
    pub calendar_season: Option<CalendarSeason>,
    pub resurgence: Option<ResurgenceState>,
    pub steel_path_honor: String,
    #[serde(default)]
    pub steel_path_cost: u32,
    pub steel_path_next_honor: String,
    pub steel_path_expiry_ms: u64,
    pub daily_reset_ms: u64,
    pub weekly_reset_ms: u64,
    pub coda_tenet_reset_ms: u64,
    #[serde(default)]
    pub tenet_reset_ms: u64,
    #[serde(default)]
    pub coda_reset_ms: u64,
}

/// Pure-math Earth cycle — unified with Plains of Eidolon / Cetus (100 min Day, 50 min Night)
/// since Warframe Update 38.5.
pub fn earth_cycle(now_ms: u64) -> PlanetaryCycle {
    let mut cyc = cetus_cycle_math(now_ms);
    "earth".clone_into(&mut cyc.id);
    "Earth".clone_into(&mut cyc.label);
    cyc
}

/// Pure-math Orb Vallis cycle (26 min 40 s = 1600 s period: 400 s Warm, 1200 s Cold).
pub fn orb_vallis_cycle(now_ms: u64) -> PlanetaryCycle {
    // Known Warframe Orb Vallis Warm start anchor: 2026-02-04T19:46:48Z (1770234408000 ms).
    const ANCHOR_MS: i64 = 1_770_234_408_000;
    const PERIOD_MS: u64 = 1_600 * MS_PER_SEC;
    const WARM_MS: u64 = 400 * MS_PER_SEC;

    let pos = (i128::from(now_ms) - i128::from(ANCHOR_MS)).rem_euclid(i128::from(PERIOD_MS)) as u64;
    let is_warm = pos < WARM_MS;
    let remaining_ms = if is_warm {
        WARM_MS - pos
    } else {
        PERIOD_MS - pos
    };
    let expiry_ms = now_ms.saturating_add(remaining_ms);
    PlanetaryCycle {
        id: "vallis".to_owned(),
        label: "Orb Vallis".to_owned(),
        state: if is_warm { "Warm" } else { "Cold" }.to_owned(),
        next_state: if is_warm { "Cold" } else { "Warm" }.to_owned(),
        expiry_ms,
        is_day_or_warm: is_warm,
    }
}

/// Derive the authoritative Cetus Plains of Eidolon cycle from DE's live `CetusSyndicate`
/// bounty `Expiry` timestamp (150 min total: first 100 min Day, final 50 min Night ending at `Expiry`).
pub fn cetus_cycle_from_bounty_expiry(bounty_expiry_ms: u64, now_ms: u64) -> PlanetaryCycle {
    let (is_day, expiry_ms) = if now_ms < bounty_expiry_ms {
        let remaining_to_night_end = bounty_expiry_ms - now_ms;
        if remaining_to_night_end > CETUS_NIGHT_MS {
            (true, bounty_expiry_ms - CETUS_NIGHT_MS)
        } else {
            (false, bounty_expiry_ms)
        }
    } else {
        // Stale payload past bounty expiry: `bounty_expiry_ms` is the exact start of the next Day.
        let pos = (now_ms - bounty_expiry_ms) % CETUS_PERIOD_MS;
        let is_day = pos < CETUS_DAY_MS;
        let remaining_ms = if is_day {
            CETUS_DAY_MS - pos
        } else {
            CETUS_PERIOD_MS - pos
        };
        let expiry_ms = now_ms.saturating_add(remaining_ms);
        (is_day, expiry_ms)
    };
    PlanetaryCycle {
        id: "cetus".to_owned(),
        label: "Cetus / Earth".to_owned(),
        state: if is_day { "Day" } else { "Night" }.to_owned(),
        next_state: if is_day { "Night" } else { "Day" }.to_owned(),
        expiry_ms,
        is_day_or_warm: is_day,
    }
}

/// Pure-math Cetus Plains of Eidolon / Earth cycle fallback (150 min period: 100 min Day, 50 min Night).
pub fn cetus_cycle_math(now_ms: u64) -> PlanetaryCycle {
    // Known Cetus Day start anchor from live DE `CetusSyndicate`: 2026-12-21T13:31:41Z.
    const ANCHOR_MS: i64 = 1_797_859_901_000;

    let pos =
        (i128::from(now_ms) - i128::from(ANCHOR_MS)).rem_euclid(i128::from(CETUS_PERIOD_MS)) as u64;
    let is_day = pos < CETUS_DAY_MS;
    let remaining_ms = if is_day {
        CETUS_DAY_MS - pos
    } else {
        CETUS_PERIOD_MS - pos
    };
    let expiry_ms = now_ms.saturating_add(remaining_ms);
    PlanetaryCycle {
        id: "cetus".to_owned(),
        label: "Cetus / Earth".to_owned(),
        state: if is_day { "Day" } else { "Night" }.to_owned(),
        next_state: if is_day { "Night" } else { "Day" }.to_owned(),
        expiry_ms,
        is_day_or_warm: is_day,
    }
}

/// Cambion Drift Fass/Vome mirrors Cetus Day/Night exactly.
pub fn cambion_drift_from_cetus(cetus: &PlanetaryCycle) -> PlanetaryCycle {
    let is_fass = cetus.is_day_or_warm;
    PlanetaryCycle {
        id: "cambion".to_owned(),
        label: "Cambion Drift".to_owned(),
        state: if is_fass { "Fass" } else { "Vome" }.to_owned(),
        next_state: if is_fass { "Vome" } else { "Fass" }.to_owned(),
        expiry_ms: cetus.expiry_ms,
        is_day_or_warm: is_fass,
    }
}

/// Pure-math Duviri Mood cycle (2-hour blocks rotating Joy -> Anger -> Envy -> Sorrow -> Fear).
pub fn duviri_mood_cycle(now_ms: u64) -> PlanetaryCycle {
    const BLOCK_MS: u64 = 2 * MS_PER_HOUR;
    // Unix epoch 0 aligns with Sorrow (index 3 in `DUVIRI_SPIRALS`), matching DE / WFCD schedule.
    const EPOCH_SPIRAL_OFFSET: usize = 3;
    let block_idx = (now_ms / BLOCK_MS) as usize;
    let spiral_idx = (block_idx + EPOCH_SPIRAL_OFFSET) % DUVIRI_SPIRALS.len();
    let cur = DUVIRI_SPIRALS[spiral_idx];
    let next = DUVIRI_SPIRALS[(spiral_idx + 1) % DUVIRI_SPIRALS.len()];
    let expiry_ms = ((now_ms / BLOCK_MS) + 1) * BLOCK_MS;
    PlanetaryCycle {
        id: "duviri".to_owned(),
        label: "Duviri".to_owned(),
        state: cur.to_owned(),
        next_state: next.to_owned(),
        expiry_ms,
        is_day_or_warm: cur == "Joy",
    }
}

/// Next daily UTC reset (`00:00 UTC`).
pub fn daily_reset_at_ms(now_ms: u64) -> u64 {
    ((now_ms / MS_PER_DAY) + 1) * MS_PER_DAY
}

/// Next weekly UTC reset (`Monday 00:00 UTC`; Unix epoch 1970-01-01 was Thursday = offset +4 days).
pub fn weekly_reset_at_ms(now_ms: u64) -> u64 {
    const FIRST_MONDAY_MS: u64 = 4 * MS_PER_DAY;
    if now_ms < FIRST_MONDAY_MS {
        return FIRST_MONDAY_MS;
    }
    let weeks_since = (now_ms - FIRST_MONDAY_MS) / MS_PER_WEEK;
    FIRST_MONDAY_MS + (weeks_since + 1) * MS_PER_WEEK
}

/// Current and next Steel Path Honors item, Steel Essence cost, and weekly Monday 00:00 UTC expiry.
pub fn steel_path_honors_with_cost(now_ms: u64) -> (&'static str, u32, &'static str, u64) {
    // Anchor: 2020-11-16T00:00:00Z (Monday) matching DE / Warframe Wiki / WFHelper rotation.
    const ANCHOR_MONDAY_MS: u64 = 1_605_484_800_000;
    let weeks = now_ms.saturating_sub(ANCHOR_MONDAY_MS) / MS_PER_WEEK;
    let idx = (weeks as usize) % STEEL_PATH_HONORS_ROTATION.len();
    let next_idx = (idx + 1) % STEEL_PATH_HONORS_ROTATION.len();
    (
        STEEL_PATH_HONORS_ROTATION[idx],
        STEEL_PATH_HONORS_COSTS[idx],
        STEEL_PATH_HONORS_ROTATION[next_idx],
        weekly_reset_at_ms(now_ms),
    )
}

/// Current and next Steel Path Honors item + weekly Monday 00:00 UTC expiry.
pub fn steel_path_honors(now_ms: u64) -> (&'static str, &'static str, u64) {
    let (cur, _cost, next, exp) = steel_path_honors_with_cost(now_ms);
    (cur, next, exp)
}

const FOUR_DAYS_MS: u64 = 4 * MS_PER_DAY;
const TENET_ANCHOR_MS: i64 = 1_449_100_800_000; // 2015-12-03T00:00:00Z
const CODA_ANCHOR_MS: i64 = 1_742_256_000_000; // 2025-03-18T00:00:00Z

fn vendor_rotation_index(now_ms: u64, anchor_ms: i64) -> i64 {
    (now_ms as i64 - anchor_ms).div_euclid(FOUR_DAYS_MS as i64)
}

/// Next 4-day Tenet Melee (Ergo Glast) UTC rotation boundary.
pub fn tenet_reset_at_ms(now_ms: u64) -> u64 {
    let idx = vendor_rotation_index(now_ms, TENET_ANCHOR_MS);
    (TENET_ANCHOR_MS + (idx + 1) * (FOUR_DAYS_MS as i64)).max(0) as u64
}

/// Next 4-day Coda Weapons (Eleanor) UTC rotation boundary.
pub fn coda_reset_at_ms(now_ms: u64) -> u64 {
    let idx = vendor_rotation_index(now_ms, CODA_ANCHOR_MS);
    (CODA_ANCHOR_MS + (idx + 1) * (FOUR_DAYS_MS as i64)).max(0) as u64
}

/// Active Eleanor Coda weapon batch (`"A"` or `"B"`) on the 8-day alternating 4-day grid.
pub fn coda_batch_at(now_ms: u64) -> &'static str {
    let idx = vendor_rotation_index(now_ms, CODA_ANCHOR_MS);
    if idx.rem_euclid(2) == 0 { "A" } else { "B" }
}

/// Weapons currently sold by Eleanor for the active Coda batch.
pub fn coda_batch_weapons(now_ms: u64) -> &'static [&'static str] {
    if coda_batch_at(now_ms) == "A" {
        &CODA_BATCH_A
    } else {
        &CODA_BATCH_B
    }
}

/// Bird 3 weekly Archon Shard color (`Azure` -> `Amber` -> `Crimson`, anchored 2022-09-12T00:00Z).
pub fn bird3_shard_color(now_ms: u64) -> &'static str {
    const BIRD3_ANCHOR_MS: i64 = 1_662_940_800_000; // 2022-09-12T00:00:00Z
    const SHARDS: [&str; 3] = ["Azure", "Amber", "Crimson"];
    let period = (3 * MS_PER_WEEK) as i64;
    let offset = (now_ms as i64 - BIRD3_ANCHOR_MS).rem_euclid(period);
    let idx = (offset / (MS_PER_WEEK as i64)) as usize;
    SHARDS[idx % SHARDS.len()]
}

/// Next 4-day Coda / Tenet Ergo Glast UTC rotation boundary (returns nearest of the two).
pub fn coda_tenet_reset_at_ms(now_ms: u64) -> u64 {
    tenet_reset_at_ms(now_ms).min(coda_reset_at_ms(now_ms))
}

/// Build an offline pure-math baseline `WorldStateSnapshot` (usable with zero network).
pub fn offline_world_state(now_ms: u64) -> WorldStateSnapshot {
    let cetus = cetus_cycle_math(now_ms);
    let cambion = cambion_drift_from_cetus(&cetus);
    let (sp_cur, sp_cost, sp_next, sp_exp) = steel_path_honors_with_cost(now_ms);
    let tenet_exp = tenet_reset_at_ms(now_ms);
    let coda_exp = coda_reset_at_ms(now_ms);
    WorldStateSnapshot {
        fetched_at_ms: now_ms,
        source: "offline-math".to_owned(),
        cycles: vec![
            cetus,
            orb_vallis_cycle(now_ms),
            cambion,
            duviri_mood_cycle(now_ms),
        ],
        steel_path_honor: sp_cur.to_owned(),
        steel_path_cost: sp_cost,
        steel_path_next_honor: sp_next.to_owned(),
        steel_path_expiry_ms: sp_exp,
        daily_reset_ms: daily_reset_at_ms(now_ms),
        weekly_reset_ms: weekly_reset_at_ms(now_ms),
        coda_tenet_reset_ms: tenet_exp.min(coda_exp),
        tenet_reset_ms: tenet_exp,
        coda_reset_ms: coda_exp,
        ..Default::default()
    }
}

/// Computed per-item Baro Ki'Teer historical visit statistics (from `user.db::baro_visits`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaroItemHistoryStats {
    pub internal_path: InternalPath,
    pub item_name: String,
    pub ducats: Option<i32>,
    pub credits: Option<i64>,
    pub appearances: usize,
    pub last_seen_ms: i64,
    pub avg_interval_days: Option<f64>,
    pub median_interval_days: Option<f64>,
    pub estimated_next_ms: Option<i64>,
    pub overdue: bool,
}

/// Compute per-item Baro Ki'Teer historical return intervals and overdue status.
pub fn compute_baro_item_history(visits: &[BaroVisit], now_ms: i64) -> Vec<BaroItemHistoryStats> {
    struct Acc {
        name: String,
        ducats: Option<i32>,
        credits: Option<i64>,
        dates: Vec<i64>,
    }

    let mut by_path: BTreeMap<InternalPath, Acc> = BTreeMap::new();
    for visit in visits {
        for item in &visit.items {
            let entry = by_path
                .entry(item.internal_path.clone())
                .or_insert_with(|| Acc {
                    name: item.item_name.clone(),
                    ducats: item.ducats,
                    credits: item.credits,
                    dates: Vec::new(),
                });
            entry.dates.push(visit.arrived_at_ms);
            if item.ducats.is_some() {
                entry.ducats = item.ducats;
            }
            if item.credits.is_some() {
                entry.credits = item.credits;
            }
        }
    }

    let mut out = Vec::with_capacity(by_path.len());
    for (path, mut acc) in by_path {
        acc.dates.sort_unstable();
        acc.dates.dedup();
        let appearances = acc.dates.len();
        let last_seen_ms = *acc.dates.last().unwrap_or(&0);
        let mut intervals_days: Vec<f64> = acc
            .dates
            .windows(2)
            .map(|w| (w[1] - w[0]) as f64 / (MS_PER_DAY as f64))
            .collect();
        let avg_interval_days = if intervals_days.is_empty() {
            None
        } else {
            Some(intervals_days.iter().sum::<f64>() / (intervals_days.len() as f64))
        };
        let median_interval_days = if intervals_days.is_empty() {
            None
        } else {
            intervals_days.sort_by(f64::total_cmp);
            let mid = intervals_days.len() / 2;
            if intervals_days.len() % 2 == 1 {
                Some(intervals_days[mid])
            } else {
                Some(f64::midpoint(intervals_days[mid - 1], intervals_days[mid]))
            }
        };
        let estimated_next_ms = median_interval_days
            .or(avg_interval_days)
            .map(|days| last_seen_ms + (days * (MS_PER_DAY as f64)) as i64);
        let overdue = estimated_next_ms.is_some_and(|est| now_ms > est);

        out.push(BaroItemHistoryStats {
            internal_path: path,
            item_name: acc.name,
            ducats: acc.ducats,
            credits: acc.credits,
            appearances,
            last_seen_ms,
            avg_interval_days,
            median_interval_days,
            estimated_next_ms,
            overdue,
        });
    }

    out.sort_by(|a, b| {
        b.overdue
            .cmp(&a.overdue)
            .then_with(|| a.last_seen_ms.cmp(&b.last_seen_ms))
            .then_with(|| a.item_name.cmp(&b.item_name))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BaroVisitItem;

    #[test]
    fn pure_math_cycles_always_expire_in_future() {
        let now = 1_765_000_000_000;
        let ws = offline_world_state(now);
        assert_eq!(ws.cycles.len(), 4);
        for c in &ws.cycles {
            assert!(c.expiry_ms > now, "cycle {} expired", c.id);
        }
        assert!(ws.daily_reset_ms > now);
        assert!(ws.weekly_reset_ms > now);
        assert!(ws.coda_tenet_reset_ms > now);
        assert_ne!(ws.steel_path_honor, "");
    }

    #[test]
    fn baro_history_computes_intervals_and_overdue() {
        let path = InternalPath::normalize("/Lotus/Upgrades/Mods/TestPrimed").expect("valid");
        let visits = vec![
            BaroVisit {
                visit_id: "v1".into(),
                arrived_at_ms: 0,
                departed_at_ms: None,
                relay_location: None,
                source: "seed".into(),
                items: vec![BaroVisitItem {
                    internal_path: path.clone(),
                    item_name: "Primed Test".into(),
                    ducats: Some(400),
                    credits: Some(150_000),
                }],
            },
            BaroVisit {
                visit_id: "v2".into(),
                arrived_at_ms: 14 * (MS_PER_DAY as i64),
                departed_at_ms: None,
                relay_location: None,
                source: "seed".into(),
                items: vec![BaroVisitItem {
                    internal_path: path,
                    item_name: "Primed Test".into(),
                    ducats: Some(400),
                    credits: Some(150_000),
                }],
            },
        ];
        let stats = compute_baro_item_history(&visits, 35 * (MS_PER_DAY as i64));
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].appearances, 2);
        assert_eq!(stats[0].median_interval_days, Some(14.0));
        assert!(stats[0].overdue);
    }

    #[test]
    fn cetus_cycle_from_bounty_expiry_matches_day_night_and_rollover() {
        // Real DE CetusSyndicate Expiry: 2026-12-21T16:01:39.967Z
        let bounty_expiry = 1_797_868_899_967u64;
        let night_start = bounty_expiry - CETUS_NIGHT_MS;

        // 22 min into Day (128 min before bounty expiry): Day ending at `bounty_expiry - 50m`.
        let day_now = 1_797_861_201_409u64;
        let day = cetus_cycle_from_bounty_expiry(bounty_expiry, day_now);
        assert_eq!(day.state, "Day");
        assert_eq!(day.next_state, "Night");
        assert!(day.is_day_or_warm);
        assert_eq!(day.expiry_ms, night_start);

        let cambion_day = cambion_drift_from_cetus(&day);
        assert_eq!(cambion_day.state, "Fass");
        assert_eq!(cambion_day.expiry_ms, night_start);

        // Exactly at night start: Night ending at `bounty_expiry`.
        let night = cetus_cycle_from_bounty_expiry(bounty_expiry, night_start);
        assert_eq!(night.state, "Night");
        assert_eq!(night.next_state, "Day");
        assert!(!night.is_day_or_warm);
        assert_eq!(night.expiry_ms, bounty_expiry);

        // Stale payload past `bounty_expiry`: rolls cleanly into next Day.
        let rolled = cetus_cycle_from_bounty_expiry(bounty_expiry, bounty_expiry + 10_000);
        assert_eq!(rolled.state, "Day");
        assert_eq!(rolled.expiry_ms, bounty_expiry + CETUS_DAY_MS);

        // `projected_at` transitions Day -> Night -> Day without stalling at expiry.
        let projected_night = day.projected_at(night_start + 5_000);
        assert_eq!(projected_night.state, "Night");
        assert_eq!(projected_night.expiry_ms, bounty_expiry);

        let projected_next_day = projected_night.projected_at(bounty_expiry + 5_000);
        assert_eq!(projected_next_day.state, "Day");
        assert_eq!(projected_next_day.expiry_ms, bounty_expiry + CETUS_DAY_MS);
    }

    #[test]
    fn duviri_and_vallis_cycles_match_live_warframe_schedule() {
        // Verified against live Warframe API at 2026-12-21T13:55:02.323Z:
        // Duviri = Joy (expiry 14:00:00Z), Orb Vallis = Cold (expiry 14:00:08Z).
        let now = 1_797_861_302_323u64;
        let duviri = duviri_mood_cycle(now);
        assert_eq!(duviri.state, "Joy");
        assert_eq!(duviri.next_state, "Anger");
        assert!(duviri.is_day_or_warm);
        assert_eq!(duviri.expiry_ms, 1_797_861_600_000);

        let next_duviri = duviri.projected_at(duviri.expiry_ms);
        assert_eq!(next_duviri.state, "Anger");
        assert_eq!(next_duviri.next_state, "Envy");

        let vallis = orb_vallis_cycle(now);
        assert_eq!(vallis.state, "Cold");
        assert_eq!(vallis.next_state, "Warm");
        assert!(!vallis.is_day_or_warm);
        assert_eq!(vallis.expiry_ms, 1_797_861_608_000);
    }

    #[test]
    fn earth_uses_unified_cetus_day_night_cycle_since_update_38_5() {
        // 2026-12-22T13:18:03Z: in-game Cetus & Earth Grineer Forest are Day (legacy 4h Earth was Night).
        let now = 1_797_945_483_000u64;
        let cetus = cetus_cycle_math(now);
        let earth = earth_cycle(now);
        assert_eq!(cetus.state, "Day");
        assert_eq!(cetus.label, "Cetus / Earth");
        assert_eq!(earth.state, cetus.state);
        assert_eq!(earth.expiry_ms, cetus.expiry_ms);

        let ws = offline_world_state(now);
        assert_eq!(ws.cycles.len(), 4);
        assert!(ws.cycles.iter().all(|c| c.id != "earth"));
        assert!(
            ws.cycles
                .iter()
                .any(|c| c.id == "cetus" && c.label == "Cetus / Earth")
        );
    }

    #[test]
    fn planetary_cycles_handle_epoch_zero_and_pre_anchor_timestamps() {
        for ts in [0u64, 1_000, 1_000_000_000_000] {
            let vallis = orb_vallis_cycle(ts);
            assert!(vallis.expiry_ms > ts);
            assert!(vallis.expiry_ms - ts <= 1_600 * MS_PER_SEC);

            let cetus = cetus_cycle_math(ts);
            assert!(cetus.expiry_ms > ts);
            assert!(cetus.expiry_ms - ts <= CETUS_PERIOD_MS);
        }
    }
}
