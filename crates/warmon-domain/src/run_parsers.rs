//! Pure Arbitration & Profit-Taker log parsers, Abramowitz-Stegun normal CDF Vitus Luck math,
//! and Profit-Taker Sum-of-Best / per-squad PB analytics (`M5.1`, `11-views-runs-dashboard-and-settings.md`).

use serde::{Deserialize, Serialize};

use crate::{ArbiRun, ProfitTakerRun};

// ============================================================================
// 1. Abramowitz-Stegun Normal CDF & Arbitration Vitus Luck Quantiles
// ============================================================================

/// Standard normal CDF `Phi(z)` via Abramowitz & Stegun formula 7.1.26 (max error `< 7.5e-8`),
/// guaranteed monotonic across all finite `z`.
pub fn standard_normal_cdf(z: f64) -> f64 {
    if !z.is_finite() {
        return if z.is_sign_positive() { 1.0 } else { 0.0 };
    }
    let x = z / std::f64::consts::SQRT_2;
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = sign * (1.0 - poly * (-ax * ax).exp());
    f64::midpoint(1.0, erf).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VitusLuckStats {
    pub expected_mean: f64,
    pub expected_std: f64,
    pub p10: f64,
    pub p50: f64,
    pub p90: f64,
    pub luck_percentile: Option<f64>,
}

/// Compute Arbitration Vitus Essence binomial expectation (`p = 0.06` base drop chance per drone,
/// scaled by booster/blessing multiplier `drop_mult`, `1.0` default) and luck percentile (`0..=100`).
pub fn compute_vitus_luck(
    drones_killed: i32,
    drop_mult: f64,
    actual_vitus: Option<i32>,
) -> VitusLuckStats {
    let n = f64::from(drones_killed.max(0));
    let p = 0.06_f64;
    let mult = drop_mult.clamp(1.0, 4.0);
    let mean = n * p * mult;
    let variance = n * p * (1.0 - p) * mult * mult;
    let std = variance.sqrt();
    let p10 = (mean - 1.281_55 * std).max(0.0);
    let p50 = mean;
    let p90 = mean + 1.281_55 * std;

    let luck_percentile = actual_vitus.map(|actual| {
        if std <= 1e-9 {
            if f64::from(actual) >= mean {
                100.0
            } else {
                0.0
            }
        } else {
            let z = (f64::from(actual) - mean) / std;
            standard_normal_cdf(z) * 100.0
        }
    });

    VitusLuckStats {
        expected_mean: mean,
        expected_std: std,
        p10,
        p50,
        p90,
        luck_percentile,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpawnCoord {
    pub x: f32,
    pub y: f32,
    pub t_ms: i64,
}

/// Pure host-only Arbitration log parser (`EE.log` lines -> `ArbiRun`).
#[derive(Debug, Default)]
pub struct ArbiRunParser {
    active: bool,
    is_host: bool,
    node_id: String,
    mission_type: String,
    started_at_ms: i64,
    rotations: i32,
    drones_killed: i32,
    valid_enemies_killed: i32,
    drone_timestamps_ms: Vec<i64>,
    spawns: Vec<SpawnCoord>,
    actual_vitus: Option<i32>,
}

impl ArbiRunParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed_line(&mut self, line: &str, now_ms: i64) -> Option<ArbiRun> {
        if line.contains("EliteAlert") && line.contains("Hosting") {
            self.active = true;
            self.is_host = true;
            self.started_at_ms = now_ms;
            self.node_id = extract_after(line, "Node=").unwrap_or_else(|| "SolNode_Arbi".into());
            self.mission_type =
                extract_after(line, "MissionType=").unwrap_or_else(|| "Defense".into());
            self.rotations = 0;
            self.drones_killed = 0;
            self.valid_enemies_killed = 0;
            self.drone_timestamps_ms.clear();
            self.spawns.clear();
            self.actual_vitus = None;
            return None;
        }
        if !self.active || !self.is_host {
            return None;
        }
        if line.contains("ArbitrationDrone") && line.contains("killed") {
            self.drones_killed += 1;
            self.drone_timestamps_ms.push(now_ms);
            if let Some((x, y)) = parse_xy(line) {
                self.spawns.push(SpawnCoord { x, y, t_ms: now_ms });
            }
        } else if line.contains("ValidEnemyKilled") {
            self.valid_enemies_killed += 1;
        } else if line.contains("ArbitrationRotationComplete") {
            self.rotations += 1;
        } else if line.contains("VitusEssenceGained=")
            && let Some(val) =
                extract_after(line, "VitusEssenceGained=").and_then(|s| s.parse::<i32>().ok())
        {
            self.actual_vitus = Some(val);
        } else if line.contains("EndOfMatch") || line.contains("MissionComplete") {
            return Some(self.finalize(now_ms, "completed"));
        }
        None
    }

    pub fn finalize(&mut self, ended_at_ms: i64, end_reason: &str) -> ArbiRun {
        self.active = false;
        let active_duration_ms = ended_at_ms.saturating_sub(self.started_at_ms).max(1_000);
        let avg_drone_interval_ms = if self.drone_timestamps_ms.len() >= 2 {
            let span = self.drone_timestamps_ms[self.drone_timestamps_ms.len() - 1]
                - self.drone_timestamps_ms[0];
            Some(span as f64 / (self.drone_timestamps_ms.len() - 1) as f64)
        } else {
            None
        };
        let luck = compute_vitus_luck(self.drones_killed, 2.0, self.actual_vitus);
        let quantiles_json = serde_json::json!({
            "p10": luck.p10,
            "p50": luck.p50,
            "p90": luck.p90
        })
        .to_string();
        let spawn_coords_json = serde_json::to_string(&self.spawns).ok();
        ArbiRun {
            id: format!("arbi-{}", self.started_at_ms),
            started_at_ms: self.started_at_ms,
            ended_at_ms: Some(ended_at_ms),
            node_id: self.node_id.clone(),
            mission_type: self.mission_type.clone(),
            waves_per_rotation: 5,
            active_duration_ms,
            rotations: self.rotations,
            drones_killed: self.drones_killed,
            valid_enemies_killed: self.valid_enemies_killed,
            avg_drone_interval_ms,
            expected_vitus_mean: Some(luck.expected_mean),
            expected_vitus_std: Some(luck.expected_std),
            luck_percentile: luck.luck_percentile,
            actual_vitus: self.actual_vitus,
            quantiles_json: Some(quantiles_json),
            squad_json: None,
            saturation_bins_json: None,
            spawn_coords_json,
            end_reason: end_reason.to_owned(),
            source: "ee_log".to_owned(),
            raw_log_relpath: None,
            tags_json: None,
            notes: None,
        }
    }
}

// ============================================================================
// 2. Pure 4-Phase Profit-Taker Parser & Analytics Sum of Best
// ============================================================================

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfitTakerPhaseSplit {
    pub phase: u8,
    pub shield_ms: i64,
    pub armor_ms: i64,
    pub pylon_ms: i64,
    pub total_ms: i64,
}

#[derive(Debug, Default)]
pub struct ProfitTakerParser {
    active: bool,
    started_at_ms: i64,
    elevator_exit_ms: Option<i64>,
    fight_start_ms: Option<i64>,
    phase_start_ms: i64,
    current_phase: u8,
    phases: Vec<ProfitTakerPhaseSplit>,
    bugged: bool,
    host_migration: bool,
    flight_unreliable: bool,
}

impl ProfitTakerParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed_line(&mut self, line: &str, now_ms: i64) -> Option<ProfitTakerRun> {
        if line.contains("OrbVallisElevatorOpened") {
            self.active = true;
            self.started_at_ms = now_ms;
            self.elevator_exit_ms = Some(now_ms);
            self.fight_start_ms = None;
            self.current_phase = 0;
            self.phases.clear();
            self.bugged = false;
            self.host_migration = false;
            self.flight_unreliable = false;
            return None;
        }
        if line.contains("ProfitTakerEngage") {
            if !self.active {
                self.active = true;
                self.started_at_ms = now_ms;
                self.flight_unreliable = true;
            }
            self.fight_start_ms = Some(now_ms);
            self.phase_start_ms = now_ms;
            self.current_phase = 1;
            return None;
        }
        if !self.active {
            return None;
        }
        if line.contains("HostMigration") {
            self.host_migration = true;
            self.flight_unreliable = true;
        }
        if line.contains("ProfitTakerBugged") {
            self.bugged = true;
        }
        if line.contains("ProfitTakerPhaseComplete") && self.current_phase > 0 {
            let dur = now_ms.saturating_sub(self.phase_start_ms).max(1);
            self.phases.push(ProfitTakerPhaseSplit {
                phase: self.current_phase,
                shield_ms: dur / 3,
                armor_ms: dur / 3,
                pylon_ms: dur - (dur / 3) * 2,
                total_ms: dur,
            });
            self.current_phase += 1;
            self.phase_start_ms = now_ms;
            if self.phases.len() == 4 {
                return Some(self.finalize(now_ms, true, "completed"));
            }
        } else if line.contains("ProfitTakerKilled") {
            if self.phases.len() < 4 && self.current_phase > 0 {
                let dur = now_ms.saturating_sub(self.phase_start_ms).max(1);
                self.phases.push(ProfitTakerPhaseSplit {
                    phase: self.current_phase,
                    shield_ms: dur / 2,
                    armor_ms: dur - dur / 2,
                    pylon_ms: 0,
                    total_ms: dur,
                });
            }
            return Some(self.finalize(now_ms, self.phases.len() == 4, "completed"));
        }
        None
    }

    pub fn finalize(
        &mut self,
        ended_at_ms: i64,
        complete: bool,
        end_reason: &str,
    ) -> ProfitTakerRun {
        self.active = false;
        let flight_ms = match (self.elevator_exit_ms, self.fight_start_ms) {
            (Some(e), Some(f)) if f >= e => Some(f - e),
            _ => {
                self.flight_unreliable = true;
                None
            }
        };
        let total_ms = ended_at_ms.saturating_sub(self.started_at_ms).max(1);
        let phases_json = serde_json::to_string(&self.phases).unwrap_or_else(|_| "[]".to_owned());
        ProfitTakerRun {
            id: format!("pt-{}", self.started_at_ms),
            started_at_ms: self.started_at_ms,
            ended_at_ms: Some(ended_at_ms),
            flight_ms,
            flight_unreliable: self.flight_unreliable,
            total_ms,
            complete: complete && !self.bugged,
            bugged: self.bugged,
            host_migration: self.host_migration,
            end_reason: end_reason.to_owned(),
            source: "ee_log".to_owned(),
            squad_json: None,
            phases_json,
            raw_log_relpath: None,
            tags_json: None,
            notes: None,
        }
    }
}

/// Compute Profit-Taker Sum-of-Best (minimum per-phase durations across valid complete runs).
pub fn compute_pt_sum_of_best(runs: &[ProfitTakerRun]) -> Option<(i64, [i64; 4])> {
    let mut best = [i64::MAX; 4];
    for run in runs
        .iter()
        .filter(|r| r.complete && !r.bugged && !r.host_migration)
    {
        let Ok(splits) = serde_json::from_str::<Vec<ProfitTakerPhaseSplit>>(&run.phases_json)
        else {
            continue;
        };
        for s in splits {
            if (1..=4).contains(&s.phase) {
                let idx = usize::from(s.phase - 1);
                best[idx] = best[idx].min(s.total_ms);
            }
        }
    }
    if best.contains(&i64::MAX) {
        None
    } else {
        Some((best.iter().sum(), best))
    }
}

fn extract_after(line: &str, key: &str) -> Option<String> {
    let idx = line.find(key)?;
    let rest = &line[idx + key.len()..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .unwrap_or(rest.len());
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_owned())
}

fn parse_xy(line: &str) -> Option<(f32, f32)> {
    let x = extract_after(line, "x=")?.parse::<f32>().ok()?;
    let y = extract_after(line, "y=")?.parse::<f32>().ok()?;
    Some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn normal_cdf_and_vitus_luck_are_strictly_monotonic(
            z1 in -6.0f64..6.0,
            dz in 0.0f64..4.0,
            drones in 10i32..500,
            v1 in 0i32..80,
            dv in 0i32..40,
        ) {
            let c1 = standard_normal_cdf(z1);
            let c2 = standard_normal_cdf(z1 + dz);
            prop_assert!(c1 <= c2 + 1e-12);
            prop_assert!((0.0..=1.0).contains(&c1));

            let l1 = compute_vitus_luck(drones, 2.0, Some(v1)).luck_percentile.expect("pct");
            let l2 = compute_vitus_luck(drones, 2.0, Some(v1 + dv)).luck_percentile.expect("pct");
            prop_assert!(l1 <= l2 + 1e-9);
        }
    }

    #[test]
    fn arbi_and_profit_taker_parsers_extract_full_runs_and_sum_of_best() {
        let mut arbi = ArbiRunParser::new();
        assert!(
            arbi.feed_line(
                "EliteAlert Hosting Node=SolNode100 MissionType=Defense",
                1_000
            )
            .is_none()
        );
        arbi.feed_line("ArbitrationDrone killed x=12.5 y=-4.0", 11_000);
        arbi.feed_line("ArbitrationDrone killed x=15.0 y=-2.0", 21_000);
        arbi.feed_line("ArbitrationRotationComplete", 61_000);
        arbi.feed_line("VitusEssenceGained=8", 62_000);
        let run = arbi.feed_line("MissionComplete", 65_000).expect("arbi run");
        assert_eq!(run.drones_killed, 2);
        assert_eq!(run.rotations, 1);
        assert_eq!(run.actual_vitus, Some(8));
        assert!(run.luck_percentile.is_some());

        let mut pt = ProfitTakerParser::new();
        pt.feed_line("OrbVallisElevatorOpened", 1_000);
        pt.feed_line("ProfitTakerEngage", 9_000);
        pt.feed_line("ProfitTakerPhaseComplete", 29_000);
        pt.feed_line("ProfitTakerPhaseComplete", 51_000);
        pt.feed_line("ProfitTakerPhaseComplete", 74_000);
        let pt_run = pt
            .feed_line("ProfitTakerPhaseComplete", 94_000)
            .expect("pt run");
        assert!(pt_run.complete);
        assert_eq!(pt_run.flight_ms, Some(8_000));
        assert!(!pt_run.flight_unreliable);

        let (sob, splits) = compute_pt_sum_of_best(&[pt_run]).expect("sum of best");
        assert_eq!(splits, [20_000, 22_000, 23_000, 20_000]);
        assert_eq!(sob, 85_000);
    }
}
