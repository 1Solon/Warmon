//! Pure `NotificationRouter` state machine (`M5.2`, `07-notifications-and-webhooks.md`):
//! - Midnight-wrapping local Quiet Hours (`start_min..end_min`)
//! - `> 3` burst batching within a short window
//! - Focus / overlay suppression dedup
//! - Quick Snooze (`snoozed_until_ms`)
//! - `1.5 s` audio cooldown (`AUDIO_COOLDOWN_MS`)
//! - `native_only_while_game_running` gate

use serde::{Deserialize, Serialize};

pub const AUDIO_COOLDOWN_MS: u64 = 1_500;
pub const BURST_WINDOW_MS: u64 = 5_000;
pub const BURST_BATCH_THRESHOLD: usize = 3;

/// Returns `true` if `local_minute_of_day` (`0..1440`) falls inside `[start_min, end_min)`,
/// cleanly handling midnight wrap-around (e.g., `23:00` = `1380` to `07:00` = `420`).
pub fn is_in_quiet_hours(local_minute_of_day: u16, start_min: u16, end_min: u16) -> bool {
    let m = local_minute_of_day % 1_440;
    let s = start_min % 1_440;
    let e = end_min % 1_440;
    if s == e {
        return false;
    }
    if s < e {
        m >= s && m < e
    } else {
        m >= s || m < e
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationPolicy {
    pub quiet_hours_enabled: bool,
    pub quiet_start_min: u16,
    pub quiet_end_min: u16,
    pub suppress_when_app_focused: bool,
    pub native_only_while_game_running: bool,
    pub audio_enabled: bool,
}

impl Default for NotificationPolicy {
    fn default() -> Self {
        Self {
            quiet_hours_enabled: false,
            quiet_start_min: 23 * 60,
            quiet_end_min: 7 * 60,
            suppress_when_app_focused: true,
            native_only_while_game_running: false,
            audio_enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingNotification {
    pub source: String,
    pub title: String,
    pub body: String,
    pub dedup_key: Option<String>,
    pub wants_native: bool,
    pub wants_audio: bool,
    pub webhook_ids: Vec<String>,
    pub overlay_already_showing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingContext {
    pub now_ms: u64,
    pub local_minute_of_day: u16,
    pub app_focused: bool,
    pub game_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteDecision {
    pub record_in_history: bool,
    pub send_native: bool,
    pub batched_native_summary: Option<String>,
    pub play_audio: bool,
    pub dispatch_webhooks: Vec<String>,
    pub suppressed_reason: Option<String>,
}

#[derive(Debug, Default)]
pub struct NotificationRouter {
    snoozed_until_ms: Option<u64>,
    last_audio_at_ms: Option<u64>,
    recent_native_sent: Vec<u64>,
}

impl NotificationRouter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_quick_snooze(&mut self, until_ms: Option<u64>) {
        self.snoozed_until_ms = until_ms;
    }

    pub fn is_snoozed(&self, now_ms: u64) -> bool {
        self.snoozed_until_ms.is_some_and(|u| now_ms < u)
    }

    pub fn route(
        &mut self,
        policy: &NotificationPolicy,
        notif: &IncomingNotification,
        ctx: &RoutingContext,
    ) -> RouteDecision {
        // Every notification is ALWAYS recorded in the 500-entry Notification History log.
        let mut decision = RouteDecision {
            record_in_history: true,
            send_native: false,
            batched_native_summary: None,
            play_audio: false,
            dispatch_webhooks: notif.webhook_ids.clone(),
            suppressed_reason: None,
        };

        if self.is_snoozed(ctx.now_ms) {
            decision.suppressed_reason = Some("quick_snooze".to_owned());
            return decision;
        }

        if policy.quiet_hours_enabled
            && is_in_quiet_hours(
                ctx.local_minute_of_day,
                policy.quiet_start_min,
                policy.quiet_end_min,
            )
        {
            decision.suppressed_reason = Some("quiet_hours".to_owned());
            return decision;
        }

        // Focus / overlay dedup suppresses redundant OS toast while still allowing webhooks.
        let native_suppressed = if notif.overlay_already_showing {
            decision.suppressed_reason = Some("overlay_dedup".to_owned());
            true
        } else if policy.suppress_when_app_focused && ctx.app_focused {
            decision.suppressed_reason = Some("app_focused".to_owned());
            true
        } else if policy.native_only_while_game_running && !ctx.game_running {
            decision.suppressed_reason = Some("game_not_running".to_owned());
            true
        } else {
            false
        };

        if notif.wants_native && !native_suppressed {
            self.recent_native_sent
                .retain(|&t| ctx.now_ms.saturating_sub(t) <= BURST_WINDOW_MS);
            self.recent_native_sent.push(ctx.now_ms);
            if self.recent_native_sent.len() > BURST_BATCH_THRESHOLD {
                decision.send_native = true;
                decision.batched_native_summary = Some(format!(
                    "{} recent WarMon alerts (latest: {})",
                    self.recent_native_sent.len(),
                    notif.title
                ));
            } else {
                decision.send_native = true;
            }
        }

        if notif.wants_audio && policy.audio_enabled && !native_suppressed {
            let cooldown_ok = self
                .last_audio_at_ms
                .is_none_or(|prev| ctx.now_ms.saturating_sub(prev) >= AUDIO_COOLDOWN_MS);
            if cooldown_ok {
                self.last_audio_at_ms = Some(ctx.now_ms);
                decision.play_audio = true;
            }
        }

        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_handles_midnight_wrap() {
        assert!(is_in_quiet_hours(23 * 60 + 30, 23 * 60, 7 * 60));
        assert!(is_in_quiet_hours(2 * 60, 23 * 60, 7 * 60));
        assert!(!is_in_quiet_hours(12 * 60, 23 * 60, 7 * 60));
        assert!(!is_in_quiet_hours(7 * 60, 23 * 60, 7 * 60));
    }

    #[test]
    fn notification_router_replay_snapshot() {
        let mut router = NotificationRouter::new();
        let policy = NotificationPolicy {
            quiet_hours_enabled: true,
            quiet_start_min: 23 * 60,
            quiet_end_min: 7 * 60,
            suppress_when_app_focused: true,
            native_only_while_game_running: false,
            audio_enabled: true,
        };
        let sample = IncomingNotification {
            source: "wfm_dm".into(),
            title: "BuyerTenno".into(),
            body: "wtb Ash Prime".into(),
            dedup_key: None,
            wants_native: true,
            wants_audio: true,
            webhook_ids: vec!["discord-1".into()],
            overlay_already_showing: false,
        };

        let mut decisions = Vec::new();
        // 1. Quiet hours (02:00) -> suppressed native & audio, webhook still routes.
        decisions.push(router.route(
            &policy,
            &sample,
            &RoutingContext {
                now_ms: 1_000,
                local_minute_of_day: 120,
                app_focused: false,
                game_running: true,
            },
        ));
        // 2..5. Daytime (14:00) burst of 4 alerts within 1s -> 1st plays audio, 2nd-4th respect 1.5s cooldown, 4th triggers burst batch!
        for i in 0..4u64 {
            decisions.push(router.route(
                &policy,
                &sample,
                &RoutingContext {
                    now_ms: 10_000 + i * 200,
                    local_minute_of_day: 14 * 60,
                    app_focused: false,
                    game_running: true,
                },
            ));
        }
        // 6. Quick Snooze active -> suppressed.
        router.set_quick_snooze(Some(60_000));
        decisions.push(router.route(
            &policy,
            &sample,
            &RoutingContext {
                now_ms: 20_000,
                local_minute_of_day: 14 * 60,
                app_focused: false,
                game_running: true,
            },
        ));

        insta::assert_json_snapshot!(decisions, @r#"
        [
          {
            "record_in_history": true,
            "send_native": false,
            "batched_native_summary": null,
            "play_audio": false,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": "quiet_hours"
          },
          {
            "record_in_history": true,
            "send_native": true,
            "batched_native_summary": null,
            "play_audio": true,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": null
          },
          {
            "record_in_history": true,
            "send_native": true,
            "batched_native_summary": null,
            "play_audio": false,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": null
          },
          {
            "record_in_history": true,
            "send_native": true,
            "batched_native_summary": null,
            "play_audio": false,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": null
          },
          {
            "record_in_history": true,
            "send_native": true,
            "batched_native_summary": "4 recent WarMon alerts (latest: BuyerTenno)",
            "play_audio": false,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": null
          },
          {
            "record_in_history": true,
            "send_native": false,
            "batched_native_summary": null,
            "play_audio": false,
            "dispatch_webhooks": [
              "discord-1"
            ],
            "suppressed_reason": "quick_snooze"
          }
        ]
        "#);
    }
}
