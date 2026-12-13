//! Mission Runs, Arbitration Runs, Profit-Taker Runs, Import Batches, and Notification History.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::InternalPath;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissionRunItem {
    pub internal_path: InternalPath,
    pub item_name: String,
    pub quantity: i64,
    pub est_plat_unit: Option<f64>,
    pub est_ducats_unit: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissionRun {
    pub id: String,
    pub ended_at_ms: i64,
    pub mission_type: Option<String>,
    pub location: Option<String>,
    pub end_reason: Option<String>,
    pub credits_gained: i64,
    pub endo_gained: i64,
    pub est_plat: Option<f64>,
    pub est_ducats: Option<i32>,
    pub sync_oid: Option<String>,
    pub is_approximate: bool,
    pub items: Vec<MissionRunItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArbiRun {
    pub id: String,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub node_id: String,
    pub mission_type: String,
    pub waves_per_rotation: i32,
    pub active_duration_ms: i64,
    pub rotations: i32,
    pub drones_killed: i32,
    pub valid_enemies_killed: i32,
    pub avg_drone_interval_ms: Option<f64>,
    pub expected_vitus_mean: Option<f64>,
    pub expected_vitus_std: Option<f64>,
    pub luck_percentile: Option<f64>,
    pub actual_vitus: Option<i32>,
    pub quantiles_json: Option<String>,
    pub squad_json: Option<String>,
    pub saturation_bins_json: Option<String>,
    pub spawn_coords_json: Option<String>,
    pub end_reason: String,
    pub source: String,
    pub raw_log_relpath: Option<String>,
    pub tags_json: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfitTakerRun {
    pub id: String,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub flight_ms: Option<i64>,
    pub flight_unreliable: bool,
    pub total_ms: i64,
    pub complete: bool,
    pub bugged: bool,
    pub host_migration: bool,
    pub end_reason: String,
    pub source: String,
    pub squad_json: Option<String>,
    pub phases_json: String,
    pub raw_log_relpath: Option<String>,
    pub tags_json: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportBatch {
    pub id: String,
    pub kind: String,
    pub source_filename: String,
    pub imported_at_ms: i64,
    pub inserted_count: i64,
    pub skipped_count: i64,
    pub rolled_back_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotificationLogEntry {
    pub id: i64,
    pub kind: String,
    pub source: String,
    pub title: String,
    pub body: Option<String>,
    pub payload: Value,
    pub created_at_ms: i64,
    pub read: bool,
}
