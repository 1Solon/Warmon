//! Pure `OverlayOrchestrator` state machine (`M4.2`, `05-overlays-ocr-and-capture.md`) and
//! exact 1–4p order-statistic `Relic Planner` & `Ducatonator` engine (`M4.4`, `09-views-progression.md §4`).

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{CatalogRelic, OverlayRole, TradeRecord};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelicQuality {
    #[default]
    Intact,
    Exceptional,
    Flawless,
    Radiant,
}

// ============================================================================
// 1. Pure OverlayOrchestrator State Machine (All 6 Roles, Modal Exclusivity,
//    Generation-Token Cancellation, Hide-Before-Capture Handshake, F7/F9)
// ============================================================================

pub const MAX_TRADE_NOTIFICATIONS: usize = 3;
pub const INTERACTIVE_UNLOCK_RELOCK_MS: u64 = 15_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCaptureRequest {
    pub role: OverlayRole,
    pub generation: u64,
    pub hide_roles: Vec<OverlayRole>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeToastItem {
    pub trade_id: String,
    pub summary: String,
    pub partner_name: Option<String>,
    pub rep_sent: bool,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlayRoleViewState {
    pub role: OverlayRole,
    pub visible: bool,
    pub generation: u64,
    pub payload_summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlaySnapshot {
    pub active_modal: Option<OverlayRole>,
    pub visible_roles: Vec<OverlayRoleViewState>,
    pub interactive_unlocked: bool,
    pub interactive_relock_at_ms: Option<u64>,
    pub trade_queue: Vec<TradeToastItem>,
    pub pending_capture: Option<PendingCaptureRequest>,
    pub last_generation: u64,
}

#[derive(Debug, Clone)]
pub enum OverlayInput {
    TriggerScan {
        role: OverlayRole,
        now_ms: u64,
    },
    CaptureFrameReady {
        role: OverlayRole,
        generation: u64,
        summary: String,
    },
    ShowStaticRole {
        role: OverlayRole,
        summary: String,
    },
    HideRole(OverlayRole),
    HideAllModals,
    ToggleInteractiveUnlock {
        now_ms: u64,
    },
    EnqueueTradeNotification {
        trade: Box<TradeRecord>,
        now_ms: u64,
        ttl_ms: u64,
    },
    TriggerPlusRep {
        now_ms: u64,
    },
    Tick {
        now_ms: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayEffect {
    RequestCapture(PendingCaptureRequest),
    CopyPlusRepToClipboard { partner: String, message: String },
    SnapshotChanged,
}

#[derive(Debug, Default)]
pub struct OverlayOrchestrator {
    generation: u64,
    active_modal: Option<OverlayRole>,
    roles: BTreeMap<OverlayRole, OverlayRoleViewState>,
    interactive_unlocked: bool,
    interactive_relock_at_ms: Option<u64>,
    trade_queue: VecDeque<TradeToastItem>,
    pending_capture: Option<PendingCaptureRequest>,
}

impl OverlayOrchestrator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_modal(role: OverlayRole) -> bool {
        matches!(
            role,
            OverlayRole::RelicRewards
                | OverlayRole::RelicPlanner
                | OverlayRole::RivenLeft
                | OverlayRole::RivenRight
                | OverlayRole::KimGuide
        )
    }

    pub fn step(&mut self, input: OverlayInput) -> Vec<OverlayEffect> {
        let mut effects = Vec::new();
        match input {
            OverlayInput::TriggerScan { role, now_ms: _ } => {
                self.generation = self.generation.saturating_add(1);
                let generation = self.generation;

                // Enforce modal exclusivity across RelicRewards / RelicPlanner / Riven.
                if Self::is_modal(role) {
                    if let Some(prev) = self.active_modal
                        && prev != role
                        && let Some(st) = self.roles.get_mut(&prev)
                    {
                        st.visible = false;
                    }
                    self.active_modal = Some(role);
                }

                // Hide-before-capture handshake: hide any currently visible overlay roles that
                // could occlude the capture ROI before taking the screenshot.
                let hide_roles: Vec<OverlayRole> = self
                    .roles
                    .values()
                    .filter(|r| r.visible)
                    .map(|r| r.role)
                    .collect();
                for r in &hide_roles {
                    if let Some(st) = self.roles.get_mut(r) {
                        st.visible = false;
                    }
                }
                let req = PendingCaptureRequest {
                    role,
                    generation,
                    hide_roles,
                };
                self.pending_capture = Some(req.clone());
                effects.push(OverlayEffect::RequestCapture(req));
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::CaptureFrameReady {
                role,
                generation,
                summary,
            } => {
                // Drop stale async OCR/WFM results whose generation token has been superseded!
                if generation != self.generation {
                    return effects;
                }
                self.pending_capture = None;
                if Self::is_modal(role) {
                    self.active_modal = Some(role);
                }
                self.roles.insert(
                    role,
                    OverlayRoleViewState {
                        role,
                        visible: true,
                        generation,
                        payload_summary: summary,
                    },
                );
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::ShowStaticRole { role, summary } => {
                if Self::is_modal(role) {
                    if let Some(prev) = self.active_modal
                        && prev != role
                        && let Some(st) = self.roles.get_mut(&prev)
                    {
                        st.visible = false;
                    }
                    self.active_modal = Some(role);
                }
                self.roles.insert(
                    role,
                    OverlayRoleViewState {
                        role,
                        visible: true,
                        generation: self.generation,
                        payload_summary: summary,
                    },
                );
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::HideRole(role) => {
                if let Some(st) = self.roles.get_mut(&role) {
                    st.visible = false;
                }
                if self.active_modal == Some(role) {
                    self.active_modal = None;
                }
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::HideAllModals => {
                self.generation = self.generation.saturating_add(1);
                self.pending_capture = None;
                self.active_modal = None;
                for role in [
                    OverlayRole::RelicRewards,
                    OverlayRole::RelicPlanner,
                    OverlayRole::RivenLeft,
                    OverlayRole::RivenRight,
                    OverlayRole::KimGuide,
                ] {
                    if let Some(st) = self.roles.get_mut(&role) {
                        st.visible = false;
                    }
                }
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::ToggleInteractiveUnlock { now_ms } => {
                self.interactive_unlocked = !self.interactive_unlocked;
                self.interactive_relock_at_ms = if self.interactive_unlocked {
                    Some(now_ms.saturating_add(INTERACTIVE_UNLOCK_RELOCK_MS))
                } else {
                    None
                };
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::EnqueueTradeNotification {
                trade,
                now_ms,
                ttl_ms,
            } => {
                let net = trade.plat_gained - trade.plat_spent;
                let summary = format!(
                    "{} ({:+}p, {} item(s))",
                    trade.trade_type,
                    net,
                    trade.items.len()
                );
                if self.trade_queue.len() >= MAX_TRADE_NOTIFICATIONS {
                    self.trade_queue.pop_front();
                }
                self.trade_queue.push_back(TradeToastItem {
                    trade_id: trade.id.clone(),
                    summary,
                    partner_name: trade.partner_name.clone(),
                    rep_sent: false,
                    expires_at_ms: now_ms.saturating_add(ttl_ms),
                });
                self.roles.insert(
                    OverlayRole::TradeNotification,
                    OverlayRoleViewState {
                        role: OverlayRole::TradeNotification,
                        visible: true,
                        generation: self.generation,
                        payload_summary: format!(
                            "{} active trade toast(s)",
                            self.trade_queue.len()
                        ),
                    },
                );
                effects.push(OverlayEffect::SnapshotChanged);
            }
            OverlayInput::TriggerPlusRep { now_ms } => {
                // F9 `+rep` acts on the newest un-repped TradeNotification and extends its TTL.
                if let Some(item) = self.trade_queue.iter_mut().rev().find(|t| !t.rep_sent) {
                    item.rep_sent = true;
                    item.expires_at_ms = item.expires_at_ms.max(now_ms.saturating_add(5_000));
                    let partner = item
                        .partner_name
                        .clone()
                        .unwrap_or_else(|| "Tenno".to_owned());
                    effects.push(OverlayEffect::CopyPlusRepToClipboard {
                        message: format!("+rep {partner} fast & smooth trade!"),
                        partner,
                    });
                    effects.push(OverlayEffect::SnapshotChanged);
                }
            }
            OverlayInput::Tick { now_ms } => {
                let mut changed = false;
                if self.interactive_unlocked
                    && self
                        .interactive_relock_at_ms
                        .is_some_and(|deadline| now_ms >= deadline)
                {
                    self.interactive_unlocked = false;
                    self.interactive_relock_at_ms = None;
                    changed = true;
                }
                let before = self.trade_queue.len();
                self.trade_queue.retain(|t| now_ms < t.expires_at_ms);
                if self.trade_queue.len() != before {
                    changed = true;
                    if self.trade_queue.is_empty()
                        && let Some(st) = self.roles.get_mut(&OverlayRole::TradeNotification)
                    {
                        st.visible = false;
                    }
                }
                if changed {
                    effects.push(OverlayEffect::SnapshotChanged);
                }
            }
        }
        effects
    }

    pub fn snapshot(&self) -> OverlaySnapshot {
        OverlaySnapshot {
            active_modal: self.active_modal,
            visible_roles: self.roles.values().filter(|r| r.visible).cloned().collect(),
            interactive_unlocked: self.interactive_unlocked,
            interactive_relock_at_ms: self.interactive_relock_at_ms,
            trade_queue: self.trade_queue.iter().cloned().collect(),
            pending_capture: self.pending_capture.clone(),
            last_generation: self.generation,
        }
    }
}

// ============================================================================
// 2. Pure Relic Planner & Ducatonator (1–4p Order-Statistic Expected Value)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelicPlannerRow {
    pub relic_path: String,
    pub relic_name: String,
    pub era: String,
    pub quality: RelicQuality,
    pub owned_count: i64,
    pub vaulted: bool,
    pub resurgence_varzia: bool,
    pub squad_size: u8,
    pub expected_plat: f64,
    /// `None` for Requiem relics (displayed as `—` in UI).
    pub expected_ducats: Option<f64>,
    pub ducats_per_plat: Option<f64>,
    pub plat_per_ducat: Option<f64>,
}

/// Exact per-rarity drop probability for `(Intact, Exceptional, Flawless, Radiant)` across 3 common,
/// 2 uncommon, and 1 rare slots.
pub fn relic_slot_probabilities(quality: RelicQuality) -> (f64, f64, f64) {
    match quality {
        RelicQuality::Intact => (0.2533, 0.11, 0.02),
        RelicQuality::Exceptional => (0.2333, 0.13, 0.04),
        RelicQuality::Flawless => (0.20, 0.17, 0.06),
        RelicQuality::Radiant => (0.1667, 0.20, 0.10),
    }
}

/// Exact expected maximum of `k` i.i.d. draws (`1..=4` players choosing the best reward) from a
/// discrete distribution `[(prob, value)]`:
/// `E[max(X_1..X_k)] = sum_i v_i * (F(v_i)^k - F(v_{i-1})^k)` where `F` is the sorted CDF.
pub fn expected_order_stat_max(outcomes: &[(f64, f64)], squad_size: u8) -> f64 {
    if outcomes.is_empty() {
        return 0.0;
    }
    let k = i32::from(squad_size.clamp(1, 4));
    let mut sorted = outcomes.to_vec();
    sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
    let total_p: f64 = sorted.iter().map(|(p, _)| *p).sum();
    if total_p <= 0.0 {
        return 0.0;
    }
    let mut cdf_prev = 0.0f64;
    let mut ev = 0.0f64;
    for (p, v) in sorted {
        let cdf_cur = (cdf_prev + p / total_p).min(1.0);
        let prob_max = cdf_cur.powi(k) - cdf_prev.powi(k);
        ev += v * prob_max;
        cdf_prev = cdf_cur;
    }
    ev
}

/// Pure selector for the `Relics` view (`Relic Planner` & `Ducatonator`).
pub fn select_relic_planner_rows(
    relics: &[CatalogRelic],
    owned_counts: &BTreeMap<String, i64>,
    item_plat_prices: &BTreeMap<String, f64>,
    item_ducats: &BTreeMap<String, i64>,
    resurgence_relics: &[String],
    quality: RelicQuality,
    squad_size: u8,
) -> Vec<RelicPlannerRow> {
    let (p_common, p_uncommon, p_rare) = relic_slot_probabilities(quality);
    let mut rows = Vec::with_capacity(relics.len());

    for relic in relics {
        let is_requiem = relic.tier.eq_ignore_ascii_case("Requiem");
        let mut plat_outcomes = Vec::with_capacity(relic.rewards.len());
        let mut ducat_outcomes = Vec::with_capacity(relic.rewards.len());

        for rew in &relic.rewards {
            let p = match rew.rarity.to_ascii_lowercase().as_str() {
                "rare" => p_rare,
                "uncommon" => p_uncommon,
                _ => p_common,
            };
            let plat = item_plat_prices
                .get(&rew.reward_name)
                .copied()
                .unwrap_or(0.0);
            plat_outcomes.push((p, plat));
            if !is_requiem {
                let duc = item_ducats
                    .get(&rew.reward_name)
                    .copied()
                    .or_else(|| rew.ducats.map(i64::from))
                    .unwrap_or_else(|| match rew.rarity.to_ascii_lowercase().as_str() {
                        "rare" => 100,
                        "uncommon" => 45,
                        _ => 15,
                    }) as f64;
                ducat_outcomes.push((p, duc));
            }
        }

        let expected_plat = expected_order_stat_max(&plat_outcomes, squad_size);
        let expected_ducats = if is_requiem {
            None
        } else {
            Some(expected_order_stat_max(&ducat_outcomes, squad_size))
        };
        let ducats_per_plat = expected_ducats.and_then(|d| {
            if expected_plat > 0.0 {
                Some(d / expected_plat)
            } else {
                None
            }
        });
        let plat_per_ducat = expected_ducats.and_then(|d| {
            if d > 0.0 {
                Some(expected_plat / d)
            } else {
                None
            }
        });

        let owned_count = owned_counts
            .get(relic.relic_path.as_str())
            .copied()
            .unwrap_or(0);
        let resurgence_varzia = resurgence_relics
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&relic.name_en));

        rows.push(RelicPlannerRow {
            relic_path: relic.relic_path.as_str().to_owned(),
            relic_name: relic.name_en.clone(),
            era: relic.tier.clone(),
            quality,
            owned_count,
            vaulted: relic.vaulted,
            resurgence_varzia,
            squad_size: squad_size.clamp(1, 4),
            expected_plat,
            expected_ducats,
            ducats_per_plat,
            plat_per_ducat,
        });
    }

    rows.sort_by(|a, b| b.expected_plat.total_cmp(&a.expected_plat));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InternalPath, RelicReward};

    #[test]
    fn overlay_orchestrator_modal_exclusivity_generation_cancel_f7_and_f9_snapshot() {
        let mut orch = OverlayOrchestrator::new();

        // 1. Trigger RelicRewards scan -> generation 1, requests capture.
        let e1 = orch.step(OverlayInput::TriggerScan {
            role: OverlayRole::RelicRewards,
            now_ms: 1_000,
        });
        assert!(matches!(e1[0], OverlayEffect::RequestCapture(ref r) if r.generation == 1));

        // 2. Before gen 1 finishes, user triggers Riven scan -> generation 2 (modal exclusivity!).
        let e2 = orch.step(OverlayInput::TriggerScan {
            role: OverlayRole::RivenLeft,
            now_ms: 1_200,
        });
        assert!(matches!(e2[0], OverlayEffect::RequestCapture(ref r) if r.generation == 2));

        // 3. Stale gen 1 result arrives late -> MUST BE DROPPED!
        let stale = orch.step(OverlayInput::CaptureFrameReady {
            role: OverlayRole::RelicRewards,
            generation: 1,
            summary: "stale".into(),
        });
        assert!(stale.is_empty(), "stale generation must be dropped");

        // 4. Current gen 2 Riven result lands.
        let _ = orch.step(OverlayInput::CaptureFrameReady {
            role: OverlayRole::RivenLeft,
            generation: 2,
            summary: "Torid +CC +CD -Zoom".into(),
        });

        // 5. F7 Interactive Unlock + auto-relock after 15s.
        let _ = orch.step(OverlayInput::ToggleInteractiveUnlock { now_ms: 2_000 });
        assert!(orch.snapshot().interactive_unlocked);
        let _ = orch.step(OverlayInput::Tick { now_ms: 17_001 });
        assert!(!orch.snapshot().interactive_unlocked);

        // 6. Enqueue 4 trade notifications -> FIFO max-3 enforced + F9 `+rep`.
        for i in 1..=4 {
            let _ = orch.step(OverlayInput::EnqueueTradeNotification {
                trade: Box::new(TradeRecord {
                    id: format!("t{i}"),
                    occurred_at_ms: i * 1000,
                    trade_type: "sale".into(),
                    partner_name: Some(format!("Buyer{i}")),
                    plat_gained: 50 * i,
                    plat_spent: 0,
                    credits_tax: None,
                    source: "live".into(),
                    source_record_id: None,
                    import_batch_id: None,
                    log_stamp: None,
                    notes: None,
                    edited_at_ms: None,
                    items: Vec::new(),
                }),
                now_ms: 20_000,
                ttl_ms: 10_000,
            });
        }
        let rep = orch.step(OverlayInput::TriggerPlusRep { now_ms: 21_000 });
        assert!(matches!(
            rep[0],
            OverlayEffect::CopyPlusRepToClipboard { ref partner, .. } if partner == "Buyer4"
        ));

        insta::assert_json_snapshot!(orch.snapshot(), @r#"
        {
          "active_modal": "riven_left",
          "visible_roles": [
            {
              "role": "riven_left",
              "visible": true,
              "generation": 2,
              "payload_summary": "Torid +CC +CD -Zoom"
            },
            {
              "role": "trade_notification",
              "visible": true,
              "generation": 2,
              "payload_summary": "3 active trade toast(s)"
            }
          ],
          "interactive_unlocked": false,
          "interactive_relock_at_ms": null,
          "trade_queue": [
            {
              "trade_id": "t2",
              "summary": "sale (+100p, 0 item(s))",
              "partner_name": "Buyer2",
              "rep_sent": false,
              "expires_at_ms": 30000
            },
            {
              "trade_id": "t3",
              "summary": "sale (+150p, 0 item(s))",
              "partner_name": "Buyer3",
              "rep_sent": false,
              "expires_at_ms": 30000
            },
            {
              "trade_id": "t4",
              "summary": "sale (+200p, 0 item(s))",
              "partner_name": "Buyer4",
              "rep_sent": true,
              "expires_at_ms": 30000
            }
          ],
          "pending_capture": null,
          "last_generation": 2
        }
        "#);
    }

    #[test]
    fn relic_planner_order_stat_ev_increases_with_squad_size_and_requiem_has_none_ducats() {
        let lith = CatalogRelic {
            relic_path: InternalPath::normalize("/Lotus/Types/Game/Projections/LithA1")
                .expect("path"),
            tier: "Lith".into(),
            code: "A1".into(),
            name_en: "Lith A1".into(),
            market_slug: None,
            vaulted: false,
            rewards: vec![
                RelicReward {
                    reward_name: "Common Part".into(),
                    reward_internal_path: None,
                    reward_market_slug: None,
                    rarity: "Common".into(),
                    chance_intact: 25.33,
                    ducats: Some(15),
                },
                RelicReward {
                    reward_name: "Rare Part".into(),
                    reward_internal_path: None,
                    reward_market_slug: None,
                    rarity: "Rare".into(),
                    chance_intact: 2.0,
                    ducats: Some(100),
                },
            ],
        };
        let req = CatalogRelic {
            relic_path: InternalPath::normalize("/Lotus/Types/Game/Projections/RequiemI")
                .expect("path"),
            tier: "Requiem".into(),
            code: "I".into(),
            name_en: "Requiem I".into(),
            market_slug: None,
            vaulted: false,
            rewards: vec![RelicReward {
                reward_name: "Lohk".into(),
                reward_internal_path: None,
                reward_market_slug: None,
                rarity: "Uncommon".into(),
                chance_intact: 11.0,
                ducats: None,
            }],
        };

        let mut prices = BTreeMap::new();
        prices.insert("Common Part".into(), 5.0);
        prices.insert("Rare Part".into(), 100.0);
        prices.insert("Lohk".into(), 15.0);

        let solo = select_relic_planner_rows(
            &[lith.clone(), req.clone()],
            &BTreeMap::new(),
            &prices,
            &BTreeMap::new(),
            &["Lith A1".into()],
            RelicQuality::Radiant,
            1,
        );
        let radshare = select_relic_planner_rows(
            &[lith, req],
            &BTreeMap::new(),
            &prices,
            &BTreeMap::new(),
            &["Lith A1".into()],
            RelicQuality::Radiant,
            4,
        );
        let lith_1p = solo.iter().find(|r| r.relic_name == "Lith A1").expect("1p");
        let lith_4p = radshare
            .iter()
            .find(|r| r.relic_name == "Lith A1")
            .expect("4p");
        assert!(lith_4p.expected_plat > lith_1p.expected_plat);
        assert!(lith_1p.resurgence_varzia);
        assert!(lith_1p.expected_ducats.is_some());

        let req_row = solo
            .iter()
            .find(|r| r.relic_name == "Requiem I")
            .expect("req");
        assert_eq!(req_row.expected_ducats, None, "Requiem ducats must be None");
    }
}
