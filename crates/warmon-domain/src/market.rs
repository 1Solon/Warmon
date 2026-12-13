//! Trading, `warframe.market`, Price Snapshot/History, Trade Ledger, Alerts, and Bulk Sell models.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{InternalPath, MarketSlug, MarketVariant};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WfmStatus {
    Ingame,
    Online,
    #[default]
    Invisible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceHold {
    pub status: WfmStatus,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WfmOrderSummary {
    pub order_id: String,
    pub seller_slug: String,
    pub seller_status: String,
    pub platinum: i64,
    pub quantity: i64,
    pub per_trade: Option<i64>,
    pub mod_rank: Option<i32>,
    pub subtype: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceSnapshot {
    pub variant: MarketVariant,
    pub top_sell: Vec<WfmOrderSummary>,
    pub top_buy: Vec<WfmOrderSummary>,
    pub live_min_sell: Option<i64>,
    pub live_max_buy: Option<i64>,
    pub wa_price_48h: Option<f64>,
    pub median_48h: Option<f64>,
    pub volume_48h: Option<i64>,
    pub hydrated_at_ms: i64,
    pub priority_tier: i32,
}

impl PriceSnapshot {
    /// Resolve primary valuation basis: fresh `wa_price_48h`, falling back to `live_min_sell`.
    pub fn primary_price(&self) -> Option<f64> {
        self.wa_price_48h
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| self.live_min_sell.map(|v| v as f64))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceHistoryDay {
    pub variant: MarketVariant,
    pub day_utc: String,
    pub volume: i64,
    pub min_price: Option<f64>,
    pub max_price: Option<f64>,
    pub open_price: Option<f64>,
    pub closed_price: Option<f64>,
    pub avg_price: Option<f64>,
    pub wa_price: Option<f64>,
    pub median: Option<f64>,
    pub donch_top: Option<f64>,
    pub donch_bot: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyMarketOrder {
    pub order_id: String,
    pub item_id: String,
    pub variant: MarketVariant,
    pub order_type: String,
    pub platinum: i64,
    pub quantity: i64,
    pub per_trade: Option<i64>,
    pub amber_stars: Option<i32>,
    pub cyan_stars: Option<i32>,
    pub visible: bool,
    pub synced_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MyRivenContract {
    pub contract_id: String,
    pub weapon_slug: String,
    pub riven_name: String,
    pub buyout_price: Option<i64>,
    pub starting_price: Option<i64>,
    pub top_bid: Option<i64>,
    pub is_direct_sell: bool,
    pub visible: bool,
    pub closed: bool,
    pub payload: Value,
    pub synced_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeDirection {
    Given,
    Received,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeItemLine {
    pub direction: TradeDirection,
    pub internal_path: Option<InternalPath>,
    pub market_slug: Option<MarketSlug>,
    pub item_name: String,
    pub quantity: i64,
    pub mod_rank: i32,
    pub subtype: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeRecord {
    pub id: String,
    pub occurred_at_ms: i64,
    pub trade_type: String,
    pub partner_name: Option<String>,
    pub plat_gained: i64,
    pub plat_spent: i64,
    pub credits_tax: Option<i64>,
    pub source: String,
    pub source_record_id: Option<String>,
    pub import_batch_id: Option<String>,
    pub log_stamp: Option<String>,
    pub notes: Option<String>,
    pub edited_at_ms: Option<i64>,
    pub items: Vec<TradeItemLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeOrderMatch {
    pub trade_id: String,
    pub match_stage: String,
    pub wfm_order_id: Option<String>,
    pub wfm_contract_id: Option<String>,
    pub matched_slug: Option<MarketSlug>,
    pub closed_qty: Option<i64>,
    pub status: String,
    pub matched_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderIntentState {
    Pending,
    InFlight,
    Succeeded,
    Failed,
    Reconciled,
}

impl OrderIntentState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Reconciled => "reconciled",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "in_flight" => Some(Self::InFlight),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "reconciled" => Some(Self::Reconciled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkSellIntent {
    pub id: String,
    pub batch_id: String,
    pub variant: MarketVariant,
    pub wfm_item_id: String,
    pub action: String,
    pub existing_order_id: Option<String>,
    pub target_platinum: i64,
    pub target_quantity: i64,
    pub per_trade: Option<i64>,
    pub visible: bool,
    pub state: OrderIntentState,
    pub wfm_order_id: Option<String>,
    pub error_text: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketAlertRule {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    pub config: Value,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketAlertHit {
    pub id: i64,
    pub rule_id: String,
    pub triggered_at_ms: i64,
    pub summary: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyWealthSnapshot {
    pub day_local: String,
    pub captured_at_ms: i64,
    pub platinum: Option<i64>,
    pub credits: Option<i64>,
    pub endo: Option<i64>,
    pub ducats: Option<i64>,
    pub aya: Option<i64>,
    pub vitus: Option<i64>,
    pub inventory_value_plat: Option<i64>,
    pub mastery_xp: Option<i64>,
    pub relics_opened: Option<i64>,
    pub trades_count: Option<i64>,
    pub extra_resources_json: Option<String>,
    pub import_batch_id: Option<String>,
}
