//! Kept-warm 6-role live overlay renderer, process/context-gated hotkeys (`F6`–`F9`),
//! and Overlay Layout Studio preview (`M4.3`, `05-overlays-ocr-and-capture.md`).

use gpui::{AnyElement, IntoElement, ParentElement, Styled, div, px};
use warmon_domain::{OverlayConfig, OverlayRole, OverlaySnapshot, TriggerAction};

use crate::components::{pill_badge, section_card};
use crate::platform_window::{PresentationTier, detect_presentation_tier};
use crate::theme::WarMonTheme;

/// Process/context-gated hotkey resolution (`F6`–`F9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyKey {
    F6,
    F7,
    F8,
    F9,
}

/// Evaluate whether a global hotkey should fire given Warframe focus & active overlay state.
pub fn resolve_context_gated_hotkey(
    key: HotkeyKey,
    warframe_foreground: bool,
    snap: &OverlaySnapshot,
) -> Option<TriggerAction> {
    if !warframe_foreground && !snap.interactive_unlocked {
        return None;
    }
    match key {
        HotkeyKey::F6 => Some(TriggerAction::ScanRiven),
        HotkeyKey::F7 => Some(TriggerAction::ToggleInteractiveUnlock),
        HotkeyKey::F8 => Some(TriggerAction::ScanRelicRewards),
        HotkeyKey::F9 => {
            if snap.trade_queue.is_empty() {
                None
            } else {
                Some(TriggerAction::TradeRep)
            }
        }
    }
}

/// All 6 live overlay roles rendered cleanly (used both by kept-warm popup/layer-shell windows
/// and by the GNOME `DegradedCompanion` Companion HUD & Layout Studio preview).
pub fn render_overlay_role_card(
    role: OverlayRole,
    snap: &OverlaySnapshot,
    cfg: &OverlayConfig,
    theme: &WarMonTheme,
) -> AnyElement {
    let role_title = match role {
        OverlayRole::RelicRewards => "Relic Rewards Overlay (F8)",
        OverlayRole::RelicPlanner => "Relic Planner Overlay",
        OverlayRole::RivenLeft => "Riven Appraisal Left (F6)",
        OverlayRole::RivenRight => "Riven Appraisal Right (Roll Compare)",
        OverlayRole::ArbiSummary => "Arbitration Summary HUD",
        OverlayRole::TradeNotification => "Trade Notification Queue (F9 +rep)",
    };
    let active_state = snap.visible_roles.iter().find(|r| r.role == role);
    let opacity = cfg.roles.get(&role).map_or(0.92, |r| r.opacity);
    let tier = detect_presentation_tier();
    let mode_label = match tier {
        PresentationTier::DegradedCompanion => "Companion HUD",
        other => other.as_str(),
    };

    let mut card = section_card(theme, role_title).child(
        div()
            .flex()
            .flex_row()
            .gap(px(6.0))
            .child(pill_badge(
                mode_label,
                theme.palette.accent,
                theme.palette.elevated,
            ))
            .child(pill_badge(
                if snap.interactive_unlocked {
                    "Interactive Unlocked (F7)"
                } else {
                    "Click-Through Locked"
                },
                if snap.interactive_unlocked {
                    theme.palette.warning
                } else {
                    theme.palette.muted
                },
                theme.palette.elevated,
            ))
            .child(pill_badge(
                format!("Opacity {:.0}%", opacity * 100.0),
                theme.palette.primary,
                theme.palette.elevated,
            )),
    );

    if let Some(st) = active_state {
        card = card.child(div().text_xs().child(st.payload_summary.clone()));
    } else {
        card = card.child(
            div()
                .text_xs()
                .text_color(theme.palette.muted.to_gpui_rgb())
                .child("Kept warm & hidden until triggered."),
        );
    }

    if role == OverlayRole::TradeNotification && !snap.trade_queue.is_empty() {
        for item in &snap.trade_queue {
            card = card.child(div().text_xs().child(format!(
                "{} · {} {}",
                item.summary,
                item.partner_name.as_deref().unwrap_or("Tenno"),
                if item.rep_sent {
                    "[+rep copied]"
                } else {
                    "[F9 +rep]"
                }
            )));
        }
    }

    card.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use warmon_domain::TradeToastItem;

    #[test]
    fn context_gated_hotkeys_respect_warframe_focus_and_trade_queue() {
        let mut snap = OverlaySnapshot::default();
        assert_eq!(
            resolve_context_gated_hotkey(HotkeyKey::F6, false, &snap),
            None
        );
        assert_eq!(
            resolve_context_gated_hotkey(HotkeyKey::F8, true, &snap),
            Some(TriggerAction::ScanRelicRewards)
        );
        assert_eq!(
            resolve_context_gated_hotkey(HotkeyKey::F9, true, &snap),
            None,
            "F9 must be gated on non-empty TradeNotification queue"
        );
        snap.trade_queue.push(TradeToastItem {
            trade_id: "t1".into(),
            summary: "sale (+50p)".into(),
            partner_name: Some("Buyer".into()),
            rep_sent: false,
            expires_at_ms: 99_999,
        });
        assert_eq!(
            resolve_context_gated_hotkey(HotkeyKey::F9, true, &snap),
            Some(TriggerAction::TradeRep)
        );
    }
}
