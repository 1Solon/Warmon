//! Pure, zero-IO WarMon domain types, canonical identifiers, algorithms, and state machines.
//!
//! This crate has zero IO, zero async, zero OS, and zero GPU dependencies.

pub mod catalog;
pub mod config;
pub mod dailies;
pub mod identifiers;
pub mod import_export;
pub mod inventory;
pub mod inventory_codec;
pub mod kim;
pub mod market;
pub mod mastery;
pub mod notifications;
pub mod overlay;
pub mod privacy;
pub mod progression;
pub mod riven;
pub mod runs;
pub mod sidebar;
pub mod telemetry;
pub mod trading;
pub mod world;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use catalog::{
    ArbiScheduleEntry, BaroVisit, BaroVisitItem, CatalogItem, CatalogRecipe, CatalogRelic,
    DropSource, GameDataLocale, RecipeIngredient, RelicRefinement, RelicReward, RelicTier,
    RivenAttributeMeta, RivenGoodRoll, RivenWeaponMeta, SeedBundle, WfmCatalogItem, WfmSetPart,
};
pub use config::{
    AnchorCorner, AppConfig, ContentDensity, HotkeyConfig, LandingRoutePref, NotificationsConfig,
    OverlayAnchor, OverlayConfig, OverlayRole, OverlayRoleConfig, PopoutWindowSpec, SoundMode,
    SourceRoutePref, WebhookTargetMeta, WindowPresentation, WorkspaceLayout, WorkspacesConfig,
};
pub use dailies::{
    AutoDailiesSnapshot, AutoTaskProgress, BUILTIN_CHECKLIST_TASKS, BuiltinTaskDef,
    CALENDAR_UPCOMING_DAY_CAP, ChecklistEntry, ChecklistGroup, ChecklistPeriod,
    ChecklistUserPeriod, CustomChecklistTask, DailiesTrackerState, MAX_CUSTOM_LABEL_LEN,
    MAX_CUSTOM_TASKS, MAX_TASK_TARGET, evaluate_auto_dailies, expiry_window_key, group_for_period,
    reset_window_key, upcoming_calendar_days, utc_day_of_year,
};
pub use identifiers::{InternalPath, MarketSlug, MarketVariant};
pub use import_export::{
    DateFormatHint, LIVE_OVERLAP_WINDOW_MS, MAX_CUSTOMIZATION_JSON_BYTES, MAX_GDPR_IMPORT_BYTES,
    MAX_GDPR_ROWS, MAX_ITEMS_PER_TRADE, StagedTradeImport, compute_source_record_id,
    escape_formula_safe_csv_cell, export_trades_csv, import_customization_json,
    infer_column_date_format, parse_gdpr_date_ms, stage_gdpr_trade_csv,
};
pub use inventory::{
    AccountBinding, CurrencyBalances, InventoryHolding, InventorySource, MasteryXpRecord,
    NormalizedInventory, OwnedRiven, PendingRecipe, SyndicateStanding, decode_mongo_oid_ms,
};
pub use inventory_codec::{
    MAX_INVENTORY_BYTES, decode_inventory_payload, decrypt_alecaframe_dat,
    diff_inventory_snapshots, pretty_print_json_lossless,
};
pub use kim::{
    KIM_CHARACTERS, KimAccountState, KimAlternativeChoice, KimCharacterAccountState,
    KimCharacterMeta, KimChoiceStep, KimDialogueGraph, KimGuideSolution, KimNodeKind,
    KimOptimizeMode, KimRawNode, KimRomanceGroup, KimSolveInput, KimTrapChoice,
    apply_node_side_effects, build_sample_preview_solution, extract_file_stem_from_dialogue_path,
    extract_kim_account_state, kim_character_for_convo_id, kim_character_for_name_or_path,
    normalize_kim_text, solve_kim_conversation,
};
pub use market::{
    BulkSellIntent, DailyWealthSnapshot, MarketAlertHit, MarketAlertRule, MyMarketOrder,
    MyRivenContract, OrderIntentState, PresenceHold, PriceHistoryDay, PriceSnapshot,
    TradeDirection, TradeItemLine, TradeOrderMatch, TradeRecord, WfmOrderSummary, WfmStatus,
};
pub use mastery::{
    ArchonShardColor, ArchonShardSlot, ArchonShardStock, ArchonShardSummary,
    CIRCUIT_INCARNON_ROTATION, CodexEntryView, CodexScanEntry, CombinedMaterialRow,
    ComponentOwnershipState, IncarnonEntryView, IncarnonInventoryState, IncarnonKind,
    IncarnonStatus, IncompleteSetEntry, IntrinsicsProgress, InventoryMasteryExtras,
    MasteryCategory, MasteryCategoryCount, MasteryComponentEntry, MasteryItemEntry,
    MasteryOverviewSummary, MasteryPlanProjection, MasteryProjection, MasteryProjectionInput,
    MasteryRoadmapProjection, MasteryStatus, MasteryUiPrefs, NATIVE_INCARNON_WEAPONS,
    PersonalProfileSummary, PlannedMasteryItem, ProgressPair, RoadmapAccessKind, RoadmapEntry,
    StarChartProgress, classify_mastery_category, codex_faction_for_path, codex_required_scans,
    compute_mastery_projection, equipment_rank_from_affinity, extract_inventory_mastery_extras,
    format_mastery_rank_label, incarnon_weapon_family, is_6k_mastery_item, is_founder_item,
    is_modular_gildable, is_rank_40_item, is_subsumable_warframe, mastery_rank_from_xp,
    mastery_xp_for_rank, match_circuit_incarnon_week, parse_intrinsics_from_player_skills,
    parse_personal_profile_json, parse_star_chart_from_missions, warframe_family_key,
};
pub use notifications::{
    AUDIO_COOLDOWN_MS, BURST_BATCH_THRESHOLD, BURST_WINDOW_MS, IncomingNotification,
    NotificationPolicy, NotificationRouter, RouteDecision, RoutingContext, is_in_quiet_hours,
};
pub use overlay::{
    INTERACTIVE_UNLOCK_RELOCK_MS, MAX_TRADE_NOTIFICATIONS, OverlayEffect, OverlayInput,
    OverlayOrchestrator, OverlayRoleViewState, OverlaySnapshot, PendingCaptureRequest,
    RelicPlannerRow, RelicQuality, TradeToastItem, expected_order_stat_max,
    relic_slot_probabilities, select_relic_planner_rows,
};
pub use privacy::PrivacyScrubber;
pub use progression::{
    FoundryStatus, MasteryRoadmapTier, OwnedRelicSpec, RelicDropOutcome, SafeToSellEvaluation,
    SafeToSellItemInput, SafeToSellRules, SyndicateGoalInput, SyndicatePlanSummary,
    compute_relic_completion_prob_dp, daily_syndicate_cap, evaluate_foundry_buildability,
    evaluate_safe_to_sell, plan_syndicate_goals, standing_step_cost,
};
pub use riven::{
    RIVEN_ROLL_MAX_30BIT, RivenGrade, RollTier, classify_roll_tier, compute_riven_endo_dissolve,
    compute_riven_jaccard, compute_riven_stat_value, decode_riven_roll_factor,
    encode_riven_roll_factor, grade_riven_30bit, grade_riven_intensity,
};
pub use runs::{ImportBatch, MissionRun, MissionRunItem, NotificationLogEntry};
pub use sidebar::{
    NavEntry, SIDEBAR_RAIL_WIDTH, SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
    SidebarSize, SidebarState,
};
pub use telemetry::{
    BootstrapContext, BootstrapKimNode, BootstrapKimSession, GameEvent, GameEventKind,
    MissionEndKind, ParsedTrade, ParsedTradeItem, ReducerOutput, RivenSessionEvent, TelemetryInput,
    TelemetryReducer, TelemetrySource, parse_bootstrap_kim_session, parse_ee_cfg_ui_scale,
    passes_debug_line_gate, strip_pua_and_mojibake,
};
pub use trading::{
    FifoPnlReport, OpenCostLot, RepriceStrategy, compute_fifo_pnl, compute_reprice_target,
    effective_daily_trades, match_trade_to_orders, reconcile_in_flight_intents,
};
pub use world::{
    AlertReward, ArchonHunt, BaroItemHistoryStats, BaroLiveItem, BaroLiveState, CODA_BATCH_A,
    CODA_BATCH_B, CalendarDay, CalendarEvent, CalendarEventKind, CalendarSeason, CircuitRotation,
    DarvoDeal, Invasion, NightwaveAct, NightwaveState, PlanetaryCycle, ResurgenceState,
    STEEL_PATH_HONORS_COSTS, STEEL_PATH_HONORS_ROTATION, SortieInfo, SyndicateBounty,
    TENET_MELEE_STOCK, VarziaLiveState, VarziaOfferItem, VendorWeaponOffering, VoidFissure,
    WorldAlert, WorldStateSnapshot, WorldWindow, bird3_shard_color, cambion_drift_from_cetus,
    cetus_cycle_from_bounty_expiry, cetus_cycle_math, coda_batch_at, coda_batch_weapons,
    coda_reset_at_ms, compute_baro_item_history, daily_reset_at_ms, duviri_mood_cycle, earth_cycle,
    offline_world_state, orb_vallis_cycle, steel_path_honors, steel_path_honors_with_cost,
    tenet_reset_at_ms, weekly_reset_at_ms,
};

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
