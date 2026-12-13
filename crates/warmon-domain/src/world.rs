//! Pure-math World State timers, live World State snapshot types, and Baro visit analytics.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{BaroVisit, InternalPath};

const MS_PER_SEC: u64 = 1_000;
const MS_PER_MIN: u64 = 60 * MS_PER_SEC;
const MS_PER_HOUR: u64 = 60 * MS_PER_MIN;
const MS_PER_DAY: u64 = 24 * MS_PER_HOUR;
const MS_PER_WEEK: u64 = 7 * MS_PER_DAY;

/// Steel Path Honors 8-week rotation starting from known UTC epoch anchor (Monday 00:00 UTC).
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

/// Duviri Mood 2-hour 5-spiral cycle.
pub const DUVIRI_SPIRALS: [&str; 5] = ["Joy", "Anger", "Envy", "Sorrow", "Fear"];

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
    pub title: String,
    pub description: String,
    pub standing: i64,
    pub is_daily: bool,
    pub is_elite: bool,
    pub expiry_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NightwaveState {
    pub season: i32,
    pub phase: i32,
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
    pub boss: String,
    pub shard_color: String,
    pub expiry_ms: u64,
    pub missions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortieInfo {
    pub boss: String,
    pub faction: String,
    pub expiry_ms: u64,
    pub missions: Vec<String>,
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
    pub darvo: Option<DarvoDeal>,
    pub nightwave: Option<NightwaveState>,
    pub baro: Option<BaroLiveState>,
    pub vendor_weapons: Vec<VendorWeaponOffering>,
    pub bounties: Vec<SyndicateBounty>,
    pub circuit: Option<CircuitRotation>,
    pub archon_hunt: Option<ArchonHunt>,
    pub sortie: Option<SortieInfo>,
    pub resurgence: Option<ResurgenceState>,
    pub steel_path_honor: String,
    pub steel_path_next_honor: String,
    pub steel_path_expiry_ms: u64,
    pub daily_reset_ms: u64,
    pub weekly_reset_ms: u64,
    pub coda_tenet_reset_ms: u64,
}

/// Pure-math Earth 4h Day / 4h Night cycle.
pub fn earth_cycle(now_ms: u64) -> PlanetaryCycle {
    const PERIOD: u64 = 8 * MS_PER_HOUR;
    const HALF: u64 = 4 * MS_PER_HOUR;
    let pos = now_ms % PERIOD;
    let is_day = pos < HALF;
    let expiry_ms = if is_day {
        now_ms - pos + HALF
    } else {
        now_ms - pos + PERIOD
    };
    PlanetaryCycle {
        id: "earth".to_owned(),
        label: "Earth".to_owned(),
        state: if is_day { "Day" } else { "Night" }.to_owned(),
        next_state: if is_day { "Night" } else { "Day" }.to_owned(),
        expiry_ms,
        is_day_or_warm: is_day,
    }
}

/// Pure-math Orb Vallis cycle (26 min 40 s = 1600 s period: 400 s Warm, 1200 s Cold).
pub fn orb_vallis_cycle(now_ms: u64) -> PlanetaryCycle {
    // Known Warframe Orb Vallis Warm start anchor: 2018-11-10T08:13:48Z (1541837628000 ms).
    const ANCHOR_MS: u64 = 1_541_837_628_000;
    const PERIOD_MS: u64 = 1_600 * MS_PER_SEC;
    const WARM_MS: u64 = 400 * MS_PER_SEC;

    let elapsed = now_ms.saturating_sub(ANCHOR_MS);
    let pos = elapsed % PERIOD_MS;
    let is_warm = pos < WARM_MS;
    let expiry_ms = if is_warm {
        now_ms - pos + WARM_MS
    } else {
        now_ms - pos + PERIOD_MS
    };
    PlanetaryCycle {
        id: "vallis".to_owned(),
        label: "Orb Vallis".to_owned(),
        state: if is_warm { "Warm" } else { "Cold" }.to_owned(),
        next_state: if is_warm { "Cold" } else { "Warm" }.to_owned(),
        expiry_ms,
        is_day_or_warm: is_warm,
    }
}

/// Pure-math Cetus Plains of Eidolon cycle fallback (150 min period: 100 min Day, 50 min Night).
pub fn cetus_cycle_math(now_ms: u64) -> PlanetaryCycle {
    // Known Cetus Day start anchor.
    const ANCHOR_MS: u64 = 1_577_836_800_000;
    const PERIOD_MS: u64 = 150 * MS_PER_MIN;
    const DAY_MS: u64 = 100 * MS_PER_MIN;

    let elapsed = now_ms.saturating_sub(ANCHOR_MS);
    let pos = elapsed % PERIOD_MS;
    let is_day = pos < DAY_MS;
    let expiry_ms = if is_day {
        now_ms - pos + DAY_MS
    } else {
        now_ms - pos + PERIOD_MS
    };
    PlanetaryCycle {
        id: "cetus".to_owned(),
        label: "Cetus".to_owned(),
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
    let block_idx = (now_ms / BLOCK_MS) as usize;
    let cur = DUVIRI_SPIRALS[block_idx % DUVIRI_SPIRALS.len()];
    let next = DUVIRI_SPIRALS[(block_idx + 1) % DUVIRI_SPIRALS.len()];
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

/// Current and next Steel Path Honors item + weekly Monday 00:00 UTC expiry.
pub fn steel_path_honors(now_ms: u64) -> (&'static str, &'static str, u64) {
    const ANCHOR_MONDAY_MS: u64 = 1_609_718_400_000; // 2021-01-04T00:00:00Z (Monday)
    let weeks = now_ms.saturating_sub(ANCHOR_MONDAY_MS) / MS_PER_WEEK;
    let idx = (weeks as usize) % STEEL_PATH_HONORS_ROTATION.len();
    let next_idx = (idx + 1) % STEEL_PATH_HONORS_ROTATION.len();
    (
        STEEL_PATH_HONORS_ROTATION[idx],
        STEEL_PATH_HONORS_ROTATION[next_idx],
        weekly_reset_at_ms(now_ms),
    )
}

/// Next 4-day Coda / Tenet Ergo Glast UTC rotation boundary.
pub fn coda_tenet_reset_at_ms(now_ms: u64) -> u64 {
    const FOUR_DAYS_MS: u64 = 4 * MS_PER_DAY;
    const ANCHOR_MS: u64 = 1_704_067_200_000; // 2024-01-01T00:00:00Z
    let elapsed = now_ms.saturating_sub(ANCHOR_MS);
    let periods = elapsed / FOUR_DAYS_MS;
    ANCHOR_MS + (periods + 1) * FOUR_DAYS_MS
}

/// Build an offline pure-math baseline `WorldStateSnapshot` (usable with zero network).
pub fn offline_world_state(now_ms: u64) -> WorldStateSnapshot {
    let cetus = cetus_cycle_math(now_ms);
    let cambion = cambion_drift_from_cetus(&cetus);
    let (sp_cur, sp_next, sp_exp) = steel_path_honors(now_ms);
    WorldStateSnapshot {
        fetched_at_ms: now_ms,
        source: "offline-math".to_owned(),
        cycles: vec![
            earth_cycle(now_ms),
            cetus,
            orb_vallis_cycle(now_ms),
            cambion,
            duviri_mood_cycle(now_ms),
        ],
        steel_path_honor: sp_cur.to_owned(),
        steel_path_next_honor: sp_next.to_owned(),
        steel_path_expiry_ms: sp_exp,
        daily_reset_ms: daily_reset_at_ms(now_ms),
        weekly_reset_ms: weekly_reset_at_ms(now_ms),
        coda_tenet_reset_ms: coda_tenet_reset_at_ms(now_ms),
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
        assert_eq!(ws.cycles.len(), 5);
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
}
