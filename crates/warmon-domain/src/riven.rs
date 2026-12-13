//! Riven 30-bit fixed-point fingerprinting, `S..F` `Riven Grade`, 44bananas `Roll Tier`,
//! Endo dissolve formula, and Jaccard similarity (`09-views-progression.md §5`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::RivenGoodRoll;

/// Maximum 30-bit fixed-point roll intensity (`0x3FFF_FFFF`).
pub const RIVEN_ROLL_MAX_30BIT: u32 = 0x3FFF_FFFF;

/// Decode a Warframe 30-bit fixed-point roll integer (`0..=0x3FFFFFFF`) to its `[0.9, 1.1]`
/// roll multiplier.
pub fn decode_riven_roll_factor(raw_30bit: u32) -> f64 {
    let clamped = raw_30bit.min(RIVEN_ROLL_MAX_30BIT);
    let t = f64::from(clamped) / f64::from(RIVEN_ROLL_MAX_30BIT);
    0.9 + 0.2 * t
}

/// Encode a `[0.9, 1.1]` roll multiplier back into a 30-bit fixed-point integer (`0..=0x3FFFFFFF`).
pub fn encode_riven_roll_factor(factor: f64) -> u32 {
    let t = ((factor - 0.9) / 0.2).clamp(0.0, 1.0);
    (t * f64::from(RIVEN_ROLL_MAX_30BIT)).round() as u32
}

/// Compute scaled Riven stat value for a given base stat, weapon disposition, rank (`0..=8`),
/// positive buff count (`2` or `3`), curse presence, whether this stat is the curse, and 30-bit roll.
pub fn compute_riven_stat_value(
    base_value: f64,
    disposition: f64,
    rank: i32,
    num_positives: usize,
    has_curse: bool,
    is_curse: bool,
    raw_30bit: u32,
) -> f64 {
    let rank_mult = f64::from(rank.clamp(0, 8) + 1);
    let roll_mult = decode_riven_roll_factor(raw_30bit);
    let combo_mult = if is_curse {
        match num_positives {
            2 => -0.495,
            _ => -0.75,
        }
    } else {
        match (num_positives, has_curse) {
            (2, false) => 0.99,
            (2, true) => 1.2375,
            (3, false) => 0.75,
            _ => 0.9375,
        }
    };
    base_value * disposition * rank_mult * combo_mult * roll_mult
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RivenGrade {
    S,
    A,
    B,
    C,
    D,
    F,
}

impl RivenGrade {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::S => "S",
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::F => "F",
        }
    }
}

/// Grade a normalized roll intensity (`0.0..=1.0`, derived from 30-bit roll or measured value within `[0.9, 1.1]`)
/// into `S..F`.
pub fn grade_riven_intensity(intensity_0_to_1: f64) -> RivenGrade {
    let p = intensity_0_to_1.clamp(0.0, 1.0);
    if p >= 0.92 {
        RivenGrade::S
    } else if p >= 0.78 {
        RivenGrade::A
    } else if p >= 0.58 {
        RivenGrade::B
    } else if p >= 0.35 {
        RivenGrade::C
    } else if p >= 0.15 {
        RivenGrade::D
    } else {
        RivenGrade::F
    }
}

pub fn grade_riven_30bit(raw_30bit: u32) -> RivenGrade {
    let t = f64::from(raw_30bit.min(RIVEN_ROLL_MAX_30BIT)) / f64::from(RIVEN_ROLL_MAX_30BIT);
    grade_riven_intensity(t)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RollTier {
    Great,
    Good,
    Ok,
    Bad,
    Unknown,
}

impl RollTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Great => "Great",
            Self::Good => "Good",
            Self::Ok => "OK",
            Self::Bad => "Bad",
            Self::Unknown => "?",
        }
    }
}

/// Classify a Riven's positive stats and optional curse against 44bananas good-roll metadata,
/// returning `RollTier::Unknown` (`"?"`) when the weapon is absent from 44bananas.
pub fn classify_roll_tier(
    positives: &[String],
    curse: Option<&str>,
    good_roll: Option<&RivenGoodRoll>,
) -> RollTier {
    let Some(meta) = good_roll else {
        return RollTier::Unknown;
    };
    let pos_set: BTreeSet<&str> = positives.iter().map(String::as_str).collect();
    let mandatory_hits = meta
        .mandatory
        .iter()
        .filter(|m| pos_set.contains(m.as_str()))
        .count();
    let optional_hits = meta
        .optional
        .iter()
        .filter(|o| pos_set.contains(o.as_str()))
        .count();
    let curse_harmful = curse.is_some_and(|c| !meta.accepted_bad.iter().any(|ok| ok == c));

    if curse_harmful {
        return RollTier::Bad;
    }
    let all_mandatory = !meta.mandatory.is_empty() && mandatory_hits == meta.mandatory.len();
    if all_mandatory && optional_hits >= 1 {
        RollTier::Great
    } else if all_mandatory || (mandatory_hits >= 1 && optional_hits >= 1) {
        RollTier::Good
    } else if mandatory_hits >= 1 || optional_hits >= 2 {
        RollTier::Ok
    } else {
        RollTier::Bad
    }
}

/// Exact Warframe Riven Endo dissolve value (`100 * (MR - 8) + 22.5 * 2^rank + 200 * rerolls`).
pub fn compute_riven_endo_dissolve(mastery_req: i32, rank: i32, rerolls: i32) -> i64 {
    let mr_part = 100.0 * f64::from((mastery_req - 8).max(0));
    let rank_part = 22.5 * 2.0_f64.powi(rank.clamp(0, 8));
    let reroll_part = 200.0 * f64::from(rerolls.max(0));
    (mr_part + rank_part + reroll_part).round() as i64
}

/// Jaccard similarity (`0.0..=1.0`) between two Riven stat sets (used for Similar WFM Contracts
/// and `ChoiceConfirmed` roll attribution).
pub fn compute_riven_jaccard(a: &[String], b: &[String]) -> f64 {
    let sa: BTreeSet<&str> = a.iter().map(String::as_str).collect();
    let sb: BTreeSet<&str> = b.iter().map(String::as_str).collect();
    let union = sa.union(&sb).count();
    if union == 0 {
        return 0.0;
    }
    let inter = sa.intersection(&sb).count();
    (inter as f64) / (union as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn riven_30bit_decode_encode_roundtrip_and_bounds(raw in 0u32..=RIVEN_ROLL_MAX_30BIT) {
            let factor = decode_riven_roll_factor(raw);
            prop_assert!((0.9..=1.1).contains(&factor));
            let reencoded = encode_riven_roll_factor(factor);
            let delta = raw.abs_diff(reencoded);
            prop_assert!(delta <= 2, "roundtrip delta {delta} > 2");
        }
    }

    #[test]
    fn riven_grades_tiers_endo_and_jaccard_work() {
        assert_eq!(grade_riven_30bit(RIVEN_ROLL_MAX_30BIT), RivenGrade::S);
        assert_eq!(grade_riven_30bit(0), RivenGrade::F);

        let meta = RivenGoodRoll {
            weapon_key: "torid".into(),
            mandatory: vec!["critical_chance".into(), "critical_damage".into()],
            optional: vec!["multishot".into()],
            accepted_bad: vec!["zoom".into()],
            updated_at_ms: 0,
        };
        assert_eq!(
            classify_roll_tier(
                &[
                    "critical_chance".into(),
                    "critical_damage".into(),
                    "multishot".into()
                ],
                Some("zoom"),
                Some(&meta)
            ),
            RollTier::Great
        );
        assert_eq!(
            classify_roll_tier(&["zoom".into()], None, None),
            RollTier::Unknown
        );

        assert_eq!(compute_riven_endo_dissolve(16, 8, 10), 8_560);

        let sim = compute_riven_jaccard(
            &["cc".into(), "cd".into(), "ms".into()],
            &["cc".into(), "cd".into(), "dmg".into()],
        );
        assert!((sim - 0.5).abs() < 1e-6);
    }
}
