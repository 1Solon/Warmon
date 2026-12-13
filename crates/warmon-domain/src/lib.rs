//! Pure, zero-IO WarMon domain types, canonical identifiers, algorithms, and state machines.
//!
//! This crate has zero IO, zero async, zero OS, and zero GPU dependencies.

pub mod identifiers;
pub mod privacy;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use identifiers::{InternalPath, MarketSlug, MarketVariant};
pub use privacy::PrivacyScrubber;

/// Domain-level error type.
#[derive(Debug, Error)]
pub enum DomainError {
    #[error("invalid internal path: {0}")]
    InvalidInternalPath(String),
    #[error("invalid market slug: {0}")]
    InvalidMarketSlug(String),
    #[error("invalid trigger action: {0}")]
    InvalidTriggerAction(String),
    #[error("parse error: {0}")]
    Parse(String),
}

/// Actions that can be triggered via global hotkeys or `warmon trigger <action>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TriggerAction {
    ScanRelicRewards,
    ScanRiven,
    ToggleInteractiveUnlock,
    TradeRep,
    ToggleOverlayVisibility,
    FocusMainWindow,
}

impl TriggerAction {
    pub fn parse_cli(input: &str) -> Result<Self, DomainError> {
        match input.trim().to_ascii_lowercase().as_str() {
            "scan-relic-rewards" | "relic-rewards" | "relics" | "f8" => Ok(Self::ScanRelicRewards),
            "scan-riven" | "riven" | "f6" => Ok(Self::ScanRiven),
            "toggle-interactive-unlock" | "interactive-unlock" | "unlock" | "f7" => {
                Ok(Self::ToggleInteractiveUnlock)
            }
            "trade-rep" | "rep" | "f9" => Ok(Self::TradeRep),
            "toggle-overlay" | "toggle-overlay-visibility" => Ok(Self::ToggleOverlayVisibility),
            "focus" | "focus-main-window" => Ok(Self::FocusMainWindow),
            other => Err(DomainError::InvalidTriggerAction(other.to_owned())),
        }
    }

    pub fn as_cli_str(self) -> &'static str {
        match self {
            Self::ScanRelicRewards => "scan-relic-rewards",
            Self::ScanRiven => "scan-riven",
            Self::ToggleInteractiveUnlock => "toggle-interactive-unlock",
            Self::TradeRep => "trade-rep",
            Self::ToggleOverlayVisibility => "toggle-overlay-visibility",
            Self::FocusMainWindow => "focus-main-window",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_action_round_trip() {
        for action in [
            TriggerAction::ScanRelicRewards,
            TriggerAction::ScanRiven,
            TriggerAction::ToggleInteractiveUnlock,
            TriggerAction::TradeRep,
            TriggerAction::ToggleOverlayVisibility,
            TriggerAction::FocusMainWindow,
        ] {
            let parsed = TriggerAction::parse_cli(action.as_cli_str()).expect("valid action");
            assert_eq!(parsed, action);
        }
    }
}
