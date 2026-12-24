//! Mission Runs, Import Batches, and Notification History.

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
