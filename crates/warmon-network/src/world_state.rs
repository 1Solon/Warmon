//! Standalone `WorldStateClient`:
//! - Primary: `api.warframe.com/cdn/worldState.php` (handling `text/html`, Mongo `$date.$numberLong`,
//!   scalar-vs-array normalization, `/Lotus/StoreItems/` stripping, expired Nightwave filtering)
//! - Challenge & localization metadata: `browse.wf/warframe-public-export-plus/` (`ExportChallenges.json`
//!   + `dict.<lang>.json`, cached in `cache.db`) with `api.warframestat.us/pc/nightwave` fallback
//! - Bounties: `oracle.browse.wf/bounty-cycle`
//! - Pure-math baseline/fallback: `warmon_domain::offline_world_state`
//! - Section fallback: `api.warframestat.us/pc` ONLY when DE fails or omits a section
//! - Live Baro `VoidTraders` -> `BaroVisit` extraction for `user.db::baro_visits` accrual

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::RwLock;
use warmon_domain::{
    AlertReward, ArchonHunt, BaroLiveItem, BaroLiveState, BaroVisit, BaroVisitItem, CalendarDay,
    CalendarEvent, CalendarEventKind, CalendarSeason, CircuitRotation, DarvoDeal, InternalPath,
    Invasion, NightwaveAct, NightwaveState, SortieInfo, SyndicateBounty, VarziaLiveState,
    VarziaOfferItem, VoidFissure, WorldAlert, WorldStateSnapshot, WorldWindow,
    cambion_drift_from_cetus, cetus_cycle_from_bounty_expiry, offline_world_state,
};

use crate::catalog_sync::WARMON_USER_AGENT;
use crate::{Clock, NetworkError, SystemClock};

#[derive(Debug, Clone)]
pub struct WorldStateEndpoints {
    pub de_worldstate_url: String,
    pub bounty_cycle_url: String,
    pub warframestat_base: String,
    pub sol_nodes_url: String,
    pub public_export_plus_base: String,
}

impl Default for WorldStateEndpoints {
    fn default() -> Self {
        Self {
            de_worldstate_url: "https://api.warframe.com/cdn/worldState.php".to_owned(),
            bounty_cycle_url: "https://oracle.browse.wf/bounty-cycle".to_owned(),
            warframestat_base: "https://api.warframestat.us/pc".to_owned(),
            sol_nodes_url:
                "https://cdn.jsdelivr.net/npm/warframe-worldstate-data@latest/data/solNodes.json"
                    .to_owned(),
            public_export_plus_base: "https://browse.wf/warframe-public-export-plus".to_owned(),
        }
    }
}

/// Activity-aware World State polling cadence (`60 s` active, `5 min` idle, `None` offline).
pub fn world_state_poll_interval_ms(
    game_running: bool,
    view_or_alerts_active: bool,
    offline: bool,
) -> Option<u64> {
    if offline {
        None
    } else if game_running || view_or_alerts_active {
        Some(60_000)
    } else {
        Some(300_000)
    }
}

type SolNodeMap = HashMap<String, (String, String)>;

#[derive(Debug, Clone, Default)]
pub struct ChallengeMeta {
    pub name_key: Option<String>,
    pub required_count: u32,
    pub standing: Option<i64>,
}

/// Parsed `ExportChallenges.json` + localization dictionary (`dict.<lang>.json`) for resolving
/// Nightwave acts and 1999 Calendar challenges.
#[derive(Debug, Clone, Default)]
pub struct ChallengeDictCache {
    pub challenges: HashMap<String, ChallengeMeta>,
    pub dict: HashMap<String, String>,
}

impl ChallengeDictCache {
    pub fn from_raw_json(challenges_json: &[u8], dict_json: &[u8]) -> Self {
        let mut challenges = HashMap::new();
        if let Ok(doc) = serde_json::from_slice::<Value>(challenges_json)
            && let Some(obj) = doc.as_object()
        {
            for (path, val) in obj {
                let name_key = val
                    .get("name")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let required_count = val
                    .get("requiredCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let standing = val.get("standing").and_then(Value::as_i64);
                challenges.insert(
                    path.clone(),
                    ChallengeMeta {
                        name_key,
                        required_count,
                        standing,
                    },
                );
            }
        }
        let dict = serde_json::from_slice::<HashMap<String, String>>(dict_json).unwrap_or_default();
        Self { challenges, dict }
    }

    pub fn is_empty(&self) -> bool {
        self.challenges.is_empty() && self.dict.is_empty()
    }

    fn resolve_dict(&self, key: Option<&str>) -> Option<&str> {
        let k = key?;
        self.dict.get(k).map(String::as_str)
    }
}

#[derive(Clone)]
pub struct WorldStateClient {
    http: reqwest::Client,
    endpoints: WorldStateEndpoints,
    clock: Arc<dyn Clock>,
    sol_nodes: Arc<RwLock<Option<SolNodeMap>>>,
    challenge_dict: Arc<RwLock<Option<Arc<ChallengeDictCache>>>>,
}

impl WorldStateClient {
    pub fn new(
        endpoints: WorldStateEndpoints,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, NetworkError> {
        let http = reqwest::Client::builder()
            .user_agent(WARMON_USER_AGENT)
            .timeout(Duration::from_secs(25))
            .build()?;
        Ok(Self {
            http,
            endpoints,
            clock,
            sol_nodes: Arc::new(RwLock::new(None)),
            challenge_dict: Arc::new(RwLock::new(None)),
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(WorldStateEndpoints::default(), Arc::new(SystemClock))
    }

    /// Seed the in-memory challenge + localization dictionary cache from `cache.db`.
    pub async fn seed_challenge_dict(&self, challenges_json: &[u8], dict_json: &[u8]) {
        let parsed = ChallengeDictCache::from_raw_json(challenges_json, dict_json);
        if !parsed.is_empty() {
            *self.challenge_dict.write().await = Some(Arc::new(parsed));
        }
    }

    /// Fetch raw `ExportChallenges.json` and `dict.<lang>.json` from `browse.wf/warframe-public-export-plus/`.
    /// Returns raw UTF-8 JSON bytes suitable for zstd storage in `cache.db`.
    pub async fn fetch_challenge_dict_raw(
        &self,
        locale_code: &str,
    ) -> Result<(Vec<u8>, Vec<u8>), NetworkError> {
        let base = self.endpoints.public_export_plus_base.trim_end_matches('/');
        if base.is_empty() {
            return Err(NetworkError::Upstream {
                status: 0,
                message: "public_export_plus_base is empty".to_owned(),
            });
        }
        let ch_url = format!("{base}/ExportChallenges.json");
        let ch_resp = self.http.get(&ch_url).send().await?;
        if !ch_resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: ch_resp.status().as_u16(),
                message: "ExportChallenges.json fetch failed".to_owned(),
            });
        }
        let ch_bytes =
            crate::read_response_bounded(ch_resp, 16 * 1024 * 1024, "ExportChallenges").await?;

        let lang = locale_code.trim().to_ascii_lowercase();
        let dict_url = format!(
            "{base}/dict.{}.json",
            if lang.is_empty() { "en" } else { &lang }
        );
        let mut dict_resp = self.http.get(&dict_url).send().await?;
        if !dict_resp.status().is_success() && lang != "en" {
            let fallback_url = format!("{base}/dict.en.json");
            dict_resp = self.http.get(&fallback_url).send().await?;
        }
        if !dict_resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: dict_resp.status().as_u16(),
                message: "dict.<lang>.json fetch failed".to_owned(),
            });
        }
        let dict_bytes =
            crate::read_response_bounded(dict_resp, 32 * 1024 * 1024, "ExportDict").await?;
        self.seed_challenge_dict(&ch_bytes, &dict_bytes).await;
        Ok((ch_bytes, dict_bytes))
    }

    /// Fetch live World State (DE primary + optional `warframestat.us` fallback on failure/omission)
    /// and extract any active Baro Ki'Teer visit for permanent `user.db::baro_visits` accrual.
    pub async fn fetch(&self) -> Result<(WorldStateSnapshot, Option<BaroVisit>), NetworkError> {
        let now_ms = self.clock.now_ms();
        let mut snap = offline_world_state(now_ms);

        match self.fetch_de_raw().await {
            Ok(doc) => {
                "de-worldstate".clone_into(&mut snap.source);
                let sol_nodes = self.load_sol_nodes_cached().await;
                let challenge_dict = self.load_challenge_dict_cached().await;
                merge_de_worldstate(
                    &mut snap,
                    &doc,
                    now_ms,
                    &sol_nodes,
                    challenge_dict.as_deref(),
                );
                // Fallback enrichment ONLY for sections DE omitted or left unresolved.
                self.enrich_missing_sections(&mut snap).await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "DE worldState.php failed; attempting warframestat.us fallback");
                self.merge_warframestat_fallback(&mut snap, now_ms).await?;
                "warframestat-fallback".clone_into(&mut snap.source);
            }
        }

        // Best-effort bounty cycle enrichment (also keeps Cetus/Earth & Cambion live if DE failed).
        if let Ok((bounties, bounty_expiry_ms)) = self.fetch_bounty_cycle().await {
            if !bounties.is_empty() {
                snap.bounties = bounties;
            }
            if snap.source != "de-worldstate"
                && let Some(exp) = bounty_expiry_ms.filter(|&e| e > 0)
            {
                apply_cetus_bounty_expiry(&mut snap, exp, now_ms);
            }
        }

        let baro_visit = extract_active_baro_visit(snap.baro.as_ref());
        Ok((snap, baro_visit))
    }

    async fn load_challenge_dict_cached(&self) -> Option<Arc<ChallengeDictCache>> {
        if let Some(existing) = self.challenge_dict.read().await.as_ref() {
            return Some(Arc::clone(existing));
        }
        if self.endpoints.public_export_plus_base.is_empty() {
            return None;
        }
        let _ = self.fetch_challenge_dict_raw("en").await;
        self.challenge_dict.read().await.clone()
    }

    async fn enrich_missing_sections(&self, snap: &mut WorldStateSnapshot) {
        let base = self.endpoints.warframestat_base.trim_end_matches('/');
        if base.is_empty() {
            return;
        }

        // 1. If any Nightwave act still lacks a human-readable description, query warframestat.us/nightwave.
        let needs_nw = snap
            .nightwave
            .as_ref()
            .is_some_and(|nw| nw.active_acts.iter().any(|a| a.description.is_empty()));
        if needs_nw
            && let Ok(resp) = self.http.get(format!("{base}/nightwave")).send().await
            && resp.status().is_success()
            && let Ok(doc) =
                crate::read_json_bounded::<Value>(resp, 4 * 1024 * 1024, "nightwave").await
            && let Some(nw) = snap.nightwave.as_mut()
            && let Some(arr) = doc.get("activeChallenges").and_then(Value::as_array)
        {
            let mut by_id: HashMap<&str, (&str, &str, Option<i64>)> = HashMap::new();
            for c in arr {
                let Some(id) = c.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let title = c.get("title").and_then(Value::as_str).unwrap_or("");
                let desc = c.get("desc").and_then(Value::as_str).unwrap_or("");
                let standing = c.get("reputation").and_then(Value::as_i64);
                by_id.insert(id, (title, desc, standing));
            }
            for act in &mut nw.active_acts {
                if act.description.is_empty()
                    && let Some(&(title, desc, standing)) = by_id.get(act.id.as_str())
                {
                    if !title.is_empty() {
                        act.title = title.to_owned();
                    }
                    if !desc.is_empty() {
                        act.description = desc.to_owned();
                    }
                    if let Some(rep) = standing {
                        act.standing = rep;
                    }
                }
            }
        }

        // 2. If Circuit choices were absent from DE worldState, fallback to warframestat.us/duviriCycle.
        if snap.circuit.is_none()
            && let Ok(resp) = self.http.get(format!("{base}/duviriCycle")).send().await
            && resp.status().is_success()
            && let Ok(doc) =
                crate::read_json_bounded::<Value>(resp, 4 * 1024 * 1024, "duviriCycle").await
            && let Some(choices) = doc.get("choices").and_then(Value::as_array)
        {
            let mut normal = Vec::new();
            let mut sp = Vec::new();
            for entry in choices {
                let cat = entry.get("category").and_then(Value::as_str).unwrap_or("");
                let items: Vec<String> = entry
                    .get("choices")
                    .and_then(Value::as_array)
                    .map_or_default(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    });
                if cat.eq_ignore_ascii_case("normal") {
                    normal = items;
                } else if cat.eq_ignore_ascii_case("hard") {
                    sp = items;
                }
            }
            if !normal.is_empty() || !sp.is_empty() {
                snap.circuit = Some(CircuitRotation {
                    normal_warframes: normal,
                    steel_path_incarnons: sp,
                    expiry_ms: snap.weekly_reset_ms,
                });
            }
        }

        // 3. If Sortie or Archon Hunt was absent from DE worldState, fallback to warframestat.us.
        self.merge_warframestat_sortie_and_archon(snap, base).await;
    }

    async fn load_sol_nodes_cached(&self) -> HashMap<String, (String, String)> {
        if let Some(existing) = self.sol_nodes.read().await.as_ref() {
            return existing.clone();
        }
        let mut parsed_map = HashMap::new();
        if !self.endpoints.sol_nodes_url.is_empty()
            && let Ok(resp) = self.http.get(&self.endpoints.sol_nodes_url).send().await
            && resp.status().is_success()
            && let Ok(doc) =
                crate::read_json_bounded::<Value>(resp, 8 * 1024 * 1024, "solNodes").await
            && let Some(obj) = doc.as_object()
        {
            for (k, v) in obj {
                let Some(name) = v.get("value").and_then(Value::as_str) else {
                    continue;
                };
                let enemy = v
                    .get("enemy")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                parsed_map.insert(k.clone(), (name.to_owned(), enemy));
            }
        }
        if !parsed_map.is_empty() {
            *self.sol_nodes.write().await = Some(parsed_map.clone());
        }
        parsed_map
    }

    async fn fetch_de_raw(&self) -> Result<Value, NetworkError> {
        let resp = self
            .http
            .get(&self.endpoints.de_worldstate_url)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: "DE worldState.php returned error".to_owned(),
            });
        }
        // DE serves `Content-Type: text/html`, so read bounded text first and parse explicitly.
        let body = crate::read_text_bounded(resp, 16 * 1024 * 1024, "DE worldState").await?;
        let parsed: Value = serde_json::from_str(&body)?;
        Ok(parsed)
    }

    async fn fetch_bounty_cycle(
        &self,
    ) -> Result<(Vec<SyndicateBounty>, Option<u64>), NetworkError> {
        let resp = self
            .http
            .get(&self.endpoints.bounty_cycle_url)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok((Vec::new(), None));
        }
        let doc: Value = crate::read_json_bounded(resp, 4 * 1024 * 1024, "bounty-cycle").await?;
        let raw_expiry_ms = doc.get("expiry").and_then(Value::as_u64);
        let expiry_ms = raw_expiry_ms.unwrap_or_else(|| self.clock.now_ms() + 9_000_000);
        let mut out = Vec::new();
        if let Some(bounties) = doc.get("bounties").and_then(Value::as_object) {
            for (syndicate, arr_val) in bounties {
                if let Some(arr) = arr_val.as_array() {
                    for (idx, b) in arr.iter().enumerate() {
                        let pool = b
                            .get("rewards")
                            .and_then(Value::as_array)
                            .map_or_default(|r| {
                                r.iter()
                                    .filter_map(Value::as_str)
                                    .map(ToOwned::to_owned)
                                    .collect()
                            });
                        out.push(SyndicateBounty {
                            syndicate: syndicate.clone(),
                            tier: format!("Tier {}", idx + 1),
                            reward_pool: pool,
                            expiry_ms,
                        });
                    }
                }
            }
        }
        Ok((out, raw_expiry_ms))
    }

    async fn merge_warframestat_fallback(
        &self,
        snap: &mut WorldStateSnapshot,
        now_ms: u64,
    ) -> Result<(), NetworkError> {
        let base = self.endpoints.warframestat_base.trim_end_matches('/');

        let void_trader_url = format!("{base}/voidTrader");
        let resp = self.http.get(&void_trader_url).send().await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: "warframestat.us fallback unavailable".to_owned(),
            });
        }
        if let Ok(vt) = crate::read_json_bounded::<Value>(resp, 4 * 1024 * 1024, "voidTrader").await
        {
            let active = vt.get("active").and_then(Value::as_bool).unwrap_or(false);
            let location = vt
                .get("location")
                .and_then(Value::as_str)
                .unwrap_or("Relay")
                .to_owned();
            let inventory = vt
                .get("inventory")
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(|it| {
                            let item_name = it.get("item").and_then(Value::as_str)?.to_owned();
                            let unique = it
                                .get("uniqueName")
                                .and_then(Value::as_str)
                                .unwrap_or(&item_name);
                            Some(BaroLiveItem {
                                internal_path: InternalPath::normalize_lossy(unique),
                                item_name,
                                ducats: it.get("ducats").and_then(Value::as_i64).unwrap_or(0)
                                    as i32,
                                credits: it.get("credits").and_then(Value::as_i64).unwrap_or(0),
                            })
                        })
                        .collect()
                });
            snap.baro = Some(BaroLiveState {
                active,
                location,
                activation_ms: now_ms,
                expiry_ms: now_ms + 48 * 3_600 * 1_000,
                inventory,
            });
        }

        if let Ok(inv_resp) = self.http.get(format!("{base}/invasions")).send().await
            && inv_resp.status().is_success()
            && let Ok(arr) =
                crate::read_json_bounded::<Vec<Value>>(inv_resp, 4 * 1024 * 1024, "invasions").await
        {
            snap.invasions = arr
                .into_iter()
                .filter(|v| !v.get("completed").and_then(Value::as_bool).unwrap_or(false))
                .map(|v| {
                    let atk = v
                        .pointer("/attackerReward/asString")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);
                    let def = v
                        .pointer("/defenderReward/asString")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned);
                    let high_value = is_high_value_reward(atk.as_deref())
                        || is_high_value_reward(def.as_deref());
                    Invasion {
                        id: v
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        node: v
                            .get("node")
                            .and_then(Value::as_str)
                            .unwrap_or("Unknown")
                            .to_owned(),
                        planet: String::new(),
                        description: v
                            .get("desc")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        attacker_faction: v
                            .get("attackingFaction")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        defender_faction: v
                            .get("defendingFaction")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        attacker_reward: atk,
                        defender_reward: def,
                        completion_pct: v.get("completion").and_then(Value::as_f64).unwrap_or(50.0),
                        vs_infested: v
                            .get("vsInfestation")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        high_value,
                    }
                })
                .collect();
        }

        self.merge_warframestat_sortie_and_archon(snap, base).await;

        Ok(())
    }

    async fn merge_warframestat_sortie_and_archon(
        &self,
        snap: &mut WorldStateSnapshot,
        base: &str,
    ) {
        if snap.sortie.is_none()
            && let Ok(resp) = self.http.get(format!("{base}/sortie")).send().await
            && resp.status().is_success()
            && let Ok(doc) =
                crate::read_json_bounded::<Value>(resp, 4 * 1024 * 1024, "sortie").await
        {
            let id = doc
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !id.is_empty() {
                let boss = doc
                    .get("boss")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let faction = doc
                    .get("faction")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let activation_ms = doc
                    .get("activation")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601_utc_ms)
                    .unwrap_or(0);
                let expiry_ms = doc
                    .get("expiry")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601_utc_ms)
                    .unwrap_or(0);
                let missions = doc
                    .get("variants")
                    .and_then(Value::as_array)
                    .map_or_default(|arr| {
                        arr.iter()
                            .filter_map(|m| {
                                let mt = m.get("missionType").and_then(Value::as_str)?;
                                let node = m.get("node").and_then(Value::as_str).unwrap_or("");
                                let modifier =
                                    m.get("modifier").and_then(Value::as_str).unwrap_or("");
                                Some(format!("{mt} - {node} - {modifier}"))
                            })
                            .collect()
                    });
                snap.sortie = Some(SortieInfo {
                    id,
                    boss,
                    faction,
                    activation_ms,
                    expiry_ms,
                    missions,
                });
            }
        }

        if snap.archon_hunt.is_none()
            && let Ok(resp) = self.http.get(format!("{base}/archonHunt")).send().await
            && resp.status().is_success()
            && let Ok(doc) =
                crate::read_json_bounded::<Value>(resp, 4 * 1024 * 1024, "archonHunt").await
        {
            let id = doc
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !id.is_empty() {
                let raw_boss = doc.get("boss").and_then(Value::as_str).unwrap_or_default();
                let shard_color = archon_shard_color_for_boss(raw_boss).to_owned();
                let boss = raw_boss
                    .strip_prefix("Archon ")
                    .unwrap_or(raw_boss)
                    .to_owned();
                let activation_ms = doc
                    .get("activation")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601_utc_ms)
                    .unwrap_or(0);
                let expiry_ms = doc
                    .get("expiry")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601_utc_ms)
                    .unwrap_or(0);
                let missions = doc
                    .get("missions")
                    .and_then(Value::as_array)
                    .map_or_default(|arr| {
                        arr.iter()
                            .filter_map(|m| {
                                let mt = m.get("type").and_then(Value::as_str)?;
                                let node = m.get("node").and_then(Value::as_str).unwrap_or("");
                                Some(format!("{mt} - {node}"))
                            })
                            .collect()
                    });
                snap.archon_hunt = Some(ArchonHunt {
                    id,
                    boss,
                    shard_color,
                    activation_ms,
                    expiry_ms,
                    missions,
                });
            }
        }
    }
}

fn archon_shard_color_for_boss(raw_boss: &str) -> &'static str {
    let upper = raw_boss.to_ascii_uppercase();
    if upper.contains("BOREAL") {
        "Azure"
    } else if upper.contains("AMAR") {
        "Crimson"
    } else {
        "Amber"
    }
}

/// Parse an RFC-3339 / ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS(.fff)Z`) into epoch ms.
fn parse_iso8601_utc_ms(iso: &str) -> Option<u64> {
    let trimmed = iso.trim().strip_suffix('Z')?;
    let (date_part, time_part) = trimmed.split_once('T')?;
    let mut date_parts = date_part.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, frac) = match time_part.split_once('.') {
        Some((hms_part, frac_part)) => (hms_part, Some(frac_part)),
        None => (time_part, None),
    };
    let mut time_parts = hms.split(':');
    let hour: u64 = time_parts.next()?.parse().ok()?;
    let min: u64 = time_parts.next()?.parse().ok()?;
    let sec: u64 = time_parts.next()?.parse().ok()?;
    if hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let ms: u64 = match frac {
        Some(frac_str) if !frac_str.is_empty() => {
            let digits: String = frac_str.chars().take(3).collect();
            let mut millis = digits.parse::<u64>().ok()?;
            for _ in digits.len()..3 {
                millis *= 10;
            }
            millis
        }
        _ => 0,
    };
    // Howard Hinnant's days_from_civil algorithm.
    let adj_year = year - i64::from(month <= 2);
    let era = adj_year.div_euclid(400);
    let yoe = (adj_year - era * 400) as u64;
    let m_adj = u64::from(if month > 2 { month - 3 } else { month + 9 });
    let doy = (153 * m_adj + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86_400_000 + (hour * 3_600 + min * 60 + sec) * 1_000 + ms)
}

/// Extract DE Mongo `$date.$numberLong` UTC epoch milliseconds.
pub fn parse_de_date_ms(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(s) = v.pointer("/$date/$numberLong").and_then(Value::as_str) {
        return s.parse::<u64>().ok();
    }
    if let Some(n) = v.pointer("/$date/$numberLong").and_then(Value::as_u64) {
        return Some(n);
    }
    v.as_u64()
}

fn active_entry(val: Option<&Value>, now_ms: u64) -> Option<&Value> {
    let v = val?;
    if let Some(arr) = v.as_array() {
        arr.iter()
            .find(|e| parse_de_date_ms(e.get("Expiry")).unwrap_or(0) > now_ms)
            .or_else(|| arr.first())
    } else if v.is_object() {
        Some(v)
    } else {
        None
    }
}

fn merge_de_worldstate(
    snap: &mut WorldStateSnapshot,
    doc: &Value,
    now_ms: u64,
    sol_nodes: &HashMap<String, (String, String)>,
    challenge_dict: Option<&ChallengeDictCache>,
) {
    // 1. Void Fissures (`ActiveMissions` + `VoidStorms`).
    let mut fissures = Vec::new();
    if let Some(arr) = doc.get("ActiveMissions").and_then(Value::as_array) {
        for m in arr {
            let expiry_ms = parse_de_date_ms(m.get("Expiry")).unwrap_or(0);
            if expiry_ms <= now_ms {
                continue;
            }
            let tier_raw = m
                .get("Modifier")
                .and_then(Value::as_str)
                .unwrap_or("VoidT1");
            let tier = map_void_tier(tier_raw);
            let raw_node = m.get("Node").and_then(Value::as_str).unwrap_or("Unknown");
            let (node_display, faction_display) = resolve_de_node(raw_node, sol_nodes);
            let raw_mt = m
                .get("MissionType")
                .and_then(Value::as_str)
                .unwrap_or("Unknown");
            fissures.push(VoidFissure {
                id: m
                    .pointer("/_id/$oid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                node: node_display,
                planet: String::new(),
                mission_type: humanize_de_mission_type(raw_mt),
                faction: faction_display,
                tier: tier.to_owned(),
                steel_path: m.get("Hard").and_then(Value::as_bool).unwrap_or(false)
                    || tier_raw.ends_with("Hard"),
                is_storm: false,
                activation_ms: parse_de_date_ms(m.get("Activation")).unwrap_or(now_ms),
                expiry_ms,
            });
        }
    }
    if let Some(storms) = doc.get("VoidStorms").and_then(Value::as_array) {
        for s in storms {
            let expiry_ms = parse_de_date_ms(s.get("Expiry")).unwrap_or(0);
            if expiry_ms <= now_ms {
                continue;
            }
            let tier_raw = s
                .get("ActiveMissionTier")
                .and_then(Value::as_str)
                .unwrap_or("VoidT1");
            let raw_node = s.get("Node").and_then(Value::as_str).unwrap_or("Railjack");
            let (node_display, faction_display) = resolve_de_node(raw_node, sol_nodes);
            fissures.push(VoidFissure {
                id: s
                    .pointer("/_id/$oid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                node: node_display,
                planet: "Proxima".to_owned(),
                mission_type: "Void Storm".to_owned(),
                faction: faction_display,
                tier: map_void_tier(tier_raw).to_owned(),
                steel_path: tier_raw.ends_with("Hard"),
                is_storm: true,
                activation_ms: parse_de_date_ms(s.get("Activation")).unwrap_or(now_ms),
                expiry_ms,
            });
        }
    }
    snap.fissures = fissures;

    // 2. Baro Ki'Teer (`VoidTraders`) with `/Lotus/StoreItems/` normalization.
    if let Some(vt) = active_entry(doc.get("VoidTraders"), now_ms) {
        let activation_ms = parse_de_date_ms(vt.get("Activation")).unwrap_or(0);
        let expiry_ms = parse_de_date_ms(vt.get("Expiry")).unwrap_or(0);
        let active = now_ms >= activation_ms && now_ms < expiry_ms;
        let raw_loc = vt.get("Node").and_then(Value::as_str).unwrap_or("Relay");
        let (location, _) = resolve_de_node(raw_loc, sol_nodes);
        let inventory = vt
            .get("Manifest")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|it| {
                        let raw_type = it.get("ItemType").and_then(Value::as_str)?;
                        if raw_type.contains("BaroTreasureBox") {
                            return None;
                        }
                        let path = InternalPath::normalize_lossy(raw_type);
                        let item_name = prettify_path_slug(path.as_str());
                        Some(BaroLiveItem {
                            internal_path: path,
                            item_name,
                            ducats: it.get("PrimePrice").and_then(Value::as_i64).unwrap_or(0)
                                as i32,
                            credits: it.get("RegularPrice").and_then(Value::as_i64).unwrap_or(0),
                        })
                    })
                    .collect()
            });
        snap.baro = Some(BaroLiveState {
            active,
            location,
            activation_ms,
            expiry_ms,
            inventory,
        });
    }

    // 2b. Varzia (`PrimeVaultTraders`).
    if let Some(vz) = active_entry(doc.get("PrimeVaultTraders"), now_ms) {
        let activation_ms = parse_de_date_ms(vz.get("Activation")).unwrap_or(0);
        let expiry_ms = parse_de_date_ms(vz.get("Expiry")).unwrap_or(0);
        let active = now_ms >= activation_ms && (expiry_ms == 0 || now_ms < expiry_ms);
        let raw_loc = vz.get("Node").and_then(Value::as_str).unwrap_or("Varzia");
        let (location, _) = resolve_de_node(raw_loc, sol_nodes);
        let inventory = vz
            .get("Manifest")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|it| {
                        let raw_type = it.get("ItemType").and_then(Value::as_str)?;
                        let path = InternalPath::normalize_lossy(raw_type);
                        let item_name = prettify_path_slug(path.as_str());
                        Some(VarziaOfferItem {
                            internal_path: path,
                            item_name,
                        })
                    })
                    .collect()
            });
        snap.varzia = Some(VarziaLiveState {
            active,
            location,
            activation_ms,
            expiry_ms,
            inventory,
        });
    }

    // 3. Darvo's Deal (`DailyDeals`).
    if let Some(deal) = active_entry(doc.get("DailyDeals"), now_ms) {
        let expiry_ms = parse_de_date_ms(deal.get("Expiry")).unwrap_or(0);
        if expiry_ms == 0 || expiry_ms > now_ms {
            let raw_item = deal
                .get("StoreItem")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path = InternalPath::normalize(raw_item).ok();
            let name = path.as_ref().map_or_else(
                || prettify_path_slug(raw_item),
                |p| prettify_path_slug(p.as_str()),
            );
            snap.darvo = Some(DarvoDeal {
                item_name: name,
                internal_path: path,
                original_price: deal
                    .get("OriginalPrice")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                sale_price: deal.get("SalePrice").and_then(Value::as_i64).unwrap_or(0),
                discount_pct: deal.get("Discount").and_then(Value::as_i64).unwrap_or(0) as i32,
                total_stock: deal.get("AmountTotal").and_then(Value::as_i64).unwrap_or(0),
                sold: deal.get("AmountSold").and_then(Value::as_i64).unwrap_or(0),
                expiry_ms,
            });
        }
    }

    // 4. Nightwave (`SeasonInfo`) — strictly filter out expired challenges (`expiry_ms > now_ms`).
    if let Some(nw) = doc.get("SeasonInfo") {
        let activation_ms = parse_de_date_ms(nw.get("Activation")).unwrap_or(0);
        let expiry_ms = parse_de_date_ms(nw.get("Expiry")).unwrap_or(0);
        let affiliation_tag = nw
            .get("AffiliationTag")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let active_acts = nw
            .get("ActiveChallenges")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        let c_exp = parse_de_date_ms(c.get("Expiry")).unwrap_or(0);
                        if c_exp > 0 && c_exp <= now_ms {
                            return None;
                        }
                        let challenge_path = c.get("Challenge").and_then(Value::as_str)?;
                        let challenge_name = challenge_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(challenge_path)
                            .to_owned();
                        let is_daily = c.get("Daily").and_then(Value::as_bool).unwrap_or(false);
                        let is_elite = challenge_path.contains("/WeeklyHard/")
                            || challenge_path.contains("Hard");
                        let (title, description, required_count, meta_standing) =
                            resolve_challenge(challenge_path, challenge_dict);
                        let standing = meta_standing.unwrap_or(if is_daily {
                            1_000
                        } else if is_elite {
                            7_000
                        } else {
                            4_500
                        });
                        Some(NightwaveAct {
                            id: c
                                .pointer("/_id/$oid")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            challenge_name,
                            title,
                            description,
                            standing,
                            required_count,
                            is_daily,
                            is_elite,
                            activation_ms: parse_de_date_ms(c.get("Activation")).unwrap_or(0),
                            expiry_ms: c_exp,
                        })
                    })
                    .collect()
            });
        snap.nightwave = Some(NightwaveState {
            season: nw.get("Season").and_then(Value::as_i64).unwrap_or(0) as i32,
            phase: nw.get("Phase").and_then(Value::as_i64).unwrap_or(0) as i32,
            affiliation_tag,
            activation_ms,
            expiry_ms,
            active_acts,
            cred_offerings: Vec::new(),
        });
    }

    // 5. Alerts (`Alerts`).
    if let Some(arr) = doc.get("Alerts").and_then(Value::as_array) {
        snap.alerts = arr
            .iter()
            .filter_map(|a| {
                let expiry_ms = parse_de_date_ms(a.get("Expiry")).unwrap_or(0);
                if expiry_ms <= now_ms {
                    return None;
                }
                let info = a.get("MissionInfo")?;
                let raw_node = info.get("location").and_then(Value::as_str).unwrap_or("");
                let (node, _) = resolve_de_node(raw_node, sol_nodes);
                let raw_mt = info
                    .get("missionType")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mission = humanize_de_mission_type(raw_mt);
                let faction =
                    humanize_faction(info.get("faction").and_then(Value::as_str).unwrap_or(""));
                let min_level = info
                    .get("minEnemyLevel")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let max_level = info
                    .get("maxEnemyLevel")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as u32;
                let reward = info.get("missionReward");
                let credits = reward
                    .and_then(|r| r.get("credits"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let mut items = Vec::new();
                if let Some(counted) = reward
                    .and_then(|r| r.get("countedItems"))
                    .and_then(Value::as_array)
                {
                    for ci in counted {
                        if let Some(raw_type) = ci.get("ItemType").and_then(Value::as_str) {
                            let norm = InternalPath::normalize_lossy(raw_type);
                            let count = ci
                                .get("ItemCount")
                                .and_then(Value::as_u64)
                                .unwrap_or(1)
                                .max(1) as u32;
                            items.push(AlertReward {
                                name: prettify_path_slug(norm.as_str()),
                                count,
                            });
                        }
                    }
                }
                if let Some(plain) = reward
                    .and_then(|r| r.get("items"))
                    .and_then(Value::as_array)
                {
                    for it in plain {
                        if let Some(raw_type) = it.as_str() {
                            let norm = InternalPath::normalize_lossy(raw_type);
                            items.push(AlertReward {
                                name: prettify_path_slug(norm.as_str()),
                                count: 1,
                            });
                        }
                    }
                }
                Some(WorldAlert {
                    id: a
                        .pointer("/_id/$oid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    activation_ms: parse_de_date_ms(a.get("Activation")).unwrap_or(0),
                    expiry_ms,
                    node,
                    mission,
                    faction,
                    min_level,
                    max_level,
                    credits,
                    items,
                })
            })
            .collect();
    }

    // 6. Invasions (scalar-vs-array normalization on `AttackerReward` / `DefenderReward`).
    if let Some(arr) = doc.get("Invasions").and_then(Value::as_array) {
        snap.invasions = arr
            .iter()
            .filter(|v| !v.get("Completed").and_then(Value::as_bool).unwrap_or(false))
            .map(|v| {
                let atk = extract_de_invasion_reward(v.get("AttackerReward"));
                let def = extract_de_invasion_reward(v.get("DefenderReward"));
                let goal = v
                    .get("Goal")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .max(1.0);
                let count = v.get("Count").and_then(Value::as_f64).unwrap_or(0.0);
                let completion_pct = ((count + goal) / (2.0 * goal) * 100.0).clamp(0.0, 100.0);
                let high_value =
                    is_high_value_reward(atk.as_deref()) || is_high_value_reward(def.as_deref());
                Invasion {
                    id: v
                        .pointer("/_id/$oid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    node: resolve_de_node(
                        v.get("Node").and_then(Value::as_str).unwrap_or("Unknown"),
                        sol_nodes,
                    )
                    .0,
                    planet: String::new(),
                    description: v
                        .get("LocTag")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    attacker_faction: v
                        .get("Faction")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    defender_faction: v
                        .get("DefenderFaction")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    attacker_reward: atk,
                    defender_reward: def,
                    completion_pct,
                    vs_infested: v
                        .get("Faction")
                        .and_then(Value::as_str)
                        .is_some_and(|f| f.contains("INFESTATION")),
                    high_value,
                }
            })
            .collect();
    }

    // 7. Sortie & Archon Hunt (`Sorties`, `LiteSorties`).
    if let Some(s) = active_entry(doc.get("Sorties"), now_ms) {
        let missions = s
            .get("Variants")
            .and_then(Value::as_array)
            .map_or_default(|v| {
                v.iter()
                    .filter_map(|m| {
                        let mt =
                            humanize_de_mission_type(m.get("missionType").and_then(Value::as_str)?);
                        let raw_node = m.get("node").and_then(Value::as_str).unwrap_or("");
                        let (node, _) = resolve_de_node(raw_node, sol_nodes);
                        let modifier = humanize_sortie_modifier(
                            m.get("modifierType").and_then(Value::as_str).unwrap_or(""),
                        );
                        Some(format!("{mt} - {node} - {modifier}"))
                    })
                    .collect()
            });
        let raw_boss = s.get("Boss").and_then(Value::as_str).unwrap_or("");
        snap.sortie = Some(SortieInfo {
            id: s
                .pointer("/_id/$oid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            boss: humanize_boss(raw_boss),
            faction: String::new(),
            activation_ms: parse_de_date_ms(s.get("Activation")).unwrap_or(0),
            expiry_ms: parse_de_date_ms(s.get("Expiry")).unwrap_or(now_ms),
            missions,
        });
    }
    if let Some(ah) = active_entry(doc.get("LiteSorties"), now_ms) {
        let raw_boss = ah.get("Boss").and_then(Value::as_str).unwrap_or("");
        let boss = humanize_boss(raw_boss);
        let shard_color = archon_shard_color_for_boss(raw_boss).to_owned();
        let missions = ah
            .get("Missions")
            .and_then(Value::as_array)
            .map_or_default(|v| {
                v.iter()
                    .filter_map(|m| {
                        let mt =
                            humanize_de_mission_type(m.get("missionType").and_then(Value::as_str)?);
                        let raw_node = m.get("node").and_then(Value::as_str).unwrap_or("");
                        let (node, _) = resolve_de_node(raw_node, sol_nodes);
                        Some(format!("{mt} - {node}"))
                    })
                    .collect()
            });
        snap.archon_hunt = Some(ArchonHunt {
            id: ah
                .pointer("/_id/$oid")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            boss,
            shard_color,
            activation_ms: parse_de_date_ms(ah.get("Activation")).unwrap_or(0),
            expiry_ms: parse_de_date_ms(ah.get("Expiry")).unwrap_or(now_ms),
            missions,
        });
    }

    // 8. The Circuit (`EndlessXpSchedule` / `EndlessXpChoices`).
    if let Some(circuit) = parse_de_circuit(doc, now_ms, snap.weekly_reset_ms) {
        snap.circuit = Some(circuit);
    }

    // 9. The Descendia (`Descents`).
    if let Some(d) = active_entry(doc.get("Descents"), now_ms) {
        let activation_ms = parse_de_date_ms(d.get("Activation")).unwrap_or(0);
        let expiry_ms = parse_de_date_ms(d.get("Expiry")).unwrap_or(0);
        if expiry_ms > 0 {
            snap.descents = Some(WorldWindow {
                activation_ms,
                expiry_ms,
            });
        }
    }

    // 10. 1999 Calendar (`KnownCalendarSeasons`).
    if let Some(cal) = active_entry(doc.get("KnownCalendarSeasons"), now_ms) {
        let activation_ms = parse_de_date_ms(cal.get("Activation")).unwrap_or(0);
        let expiry_ms = parse_de_date_ms(cal.get("Expiry")).unwrap_or(0);
        let season_raw = cal.get("Season").and_then(Value::as_str).unwrap_or("");
        let season = normalize_calendar_season(season_raw);
        let days = parse_calendar_days(cal.get("Days"), challenge_dict);
        snap.calendar_season = Some(CalendarSeason {
            activation_ms,
            expiry_ms,
            season,
            days,
        });
    }

    // 11. Live Cetus / Earth & Cambion Drift cycles (`SyndicateMissions` -> `CetusSyndicate`).
    if let Some(cetus_expiry_ms) = doc
        .get("SyndicateMissions")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|m| m.get("Tag").and_then(Value::as_str) == Some("CetusSyndicate"))
        })
        .and_then(|m| parse_de_date_ms(m.get("Expiry")))
        .filter(|&exp| exp > 0)
    {
        apply_cetus_bounty_expiry(snap, cetus_expiry_ms, now_ms);
    }
}

fn apply_cetus_bounty_expiry(snap: &mut WorldStateSnapshot, cetus_expiry_ms: u64, now_ms: u64) {
    let cetus = cetus_cycle_from_bounty_expiry(cetus_expiry_ms, now_ms);
    let cambion = cambion_drift_from_cetus(&cetus);
    if let Some(slot) = snap.cycles.iter_mut().find(|c| c.id == "cetus") {
        *slot = cetus;
    } else {
        snap.cycles.push(cetus);
    }
    if let Some(slot) = snap.cycles.iter_mut().find(|c| c.id == "cambion") {
        *slot = cambion;
    } else {
        snap.cycles.push(cambion);
    }
}

fn parse_de_circuit(doc: &Value, now_ms: u64, fallback_expiry_ms: u64) -> Option<CircuitRotation> {
    let active_sched = doc
        .get("EndlessXpSchedule")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter().find(|e| {
                let from = parse_de_date_ms(e.get("Activation")).unwrap_or(0);
                let to = parse_de_date_ms(e.get("Expiry")).unwrap_or(0);
                from <= now_ms && (to == 0 || to > now_ms)
            })
        });
    let expiry_ms = active_sched
        .and_then(|e| parse_de_date_ms(e.get("Expiry")))
        .filter(|&v| v > 0)
        .unwrap_or(fallback_expiry_ms);
    let categories = active_sched
        .and_then(|e| e.get("CategoryChoices"))
        .or_else(|| doc.get("EndlessXpChoices"))
        .and_then(Value::as_array)?;

    let mut normal = Vec::new();
    let mut hard = Vec::new();
    for entry in categories {
        let cat = entry.get("Category").and_then(Value::as_str).unwrap_or("");
        let choices: Vec<String> = entry
            .get("Choices")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(split_camel_case)
                    .collect()
            });
        if cat == "EXC_NORMAL" {
            normal = choices;
        } else if cat == "EXC_HARD" {
            hard = choices;
        }
    }
    if normal.is_empty() && hard.is_empty() {
        None
    } else {
        Some(CircuitRotation {
            normal_warframes: normal,
            steel_path_incarnons: hard,
            expiry_ms,
        })
    }
}

fn parse_calendar_days(
    val: Option<&Value>,
    challenge_dict: Option<&ChallengeDictCache>,
) -> Vec<CalendarDay> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|entry| {
            let day = entry.get("day").and_then(Value::as_u64).unwrap_or(0) as u32;
            let events: Vec<CalendarEvent> = entry
                .get("events")
                .and_then(Value::as_array)
                .map_or_default(|ev_arr| {
                    ev_arr
                        .iter()
                        .filter_map(|ev| parse_calendar_event(ev, challenge_dict))
                        .collect()
                });
            if events.is_empty() {
                None
            } else {
                Some(CalendarDay { day, events })
            }
        })
        .collect()
}

fn parse_calendar_event(
    ev: &Value,
    challenge_dict: Option<&ChallengeDictCache>,
) -> Option<CalendarEvent> {
    if let Some(ch_path) = ev.get("challenge").and_then(Value::as_str) {
        let (title, description, _req, _standing) = resolve_challenge(ch_path, challenge_dict);
        let label = normalize_shouted(&title);
        return Some(CalendarEvent {
            kind: CalendarEventKind::Challenge,
            label,
            description: (!description.is_empty()).then_some(description),
            internal_path: None,
        });
    }
    if let Some(rew_raw) = ev.get("reward").and_then(Value::as_str) {
        let path = InternalPath::normalize_lossy(rew_raw);
        let label = normalize_shouted(&prettify_path_slug(path.as_str()));
        return Some(CalendarEvent {
            kind: CalendarEventKind::Reward,
            label,
            description: None,
            internal_path: Some(path),
        });
    }
    if let Some(upg_raw) = ev.get("upgrade").and_then(Value::as_str) {
        return Some(CalendarEvent {
            kind: CalendarEventKind::Upgrade,
            label: prettify_path_slug(upg_raw),
            description: None,
            internal_path: None,
        });
    }
    None
}

fn resolve_challenge(
    challenge_path: &str,
    cache: Option<&ChallengeDictCache>,
) -> (String, String, u32, Option<i64>) {
    if let Some(cd) = cache
        && let Some(meta) = cd.challenges.get(challenge_path)
    {
        let count = meta.required_count;
        let name_raw = cd.resolve_dict(meta.name_key.as_deref());
        let title = name_raw
            .map(|s| clean_challenge_text(s, count))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| prettify_path_slug(challenge_path));
        let desc_key = meta
            .name_key
            .as_deref()
            .and_then(|k| k.strip_suffix("_Name").map(|p| format!("{p}_Description")));
        let desc = cd
            .resolve_dict(desc_key.as_deref())
            .map_or_default(|s| clean_challenge_text(s, count));
        return (title, desc, count, meta.standing);
    }
    (prettify_path_slug(challenge_path), String::new(), 0, None)
}

fn clean_challenge_text(raw: &str, count: u32) -> String {
    let mut s = if count > 0 {
        raw.replace("|COUNT|", &count.to_string())
    } else {
        raw.replace("|COUNT|", "X")
    };
    s = s.replace("|ALLY|", "Ally");
    // Strip |OPEN_COLOR|...|CLOSE_COLOR| tags.
    while let Some(start) = s.find("|OPEN_COLOR|") {
        if let Some(end_rel) = s[start..].find("|CLOSE_COLOR|") {
            let end = start + end_rel + "|CLOSE_COLOR|".len();
            s.replace_range(start..end, "");
        } else {
            break;
        }
    }
    // Strip <DT_*> damage-type icon tags.
    while let Some(start) = s.find("<DT_") {
        if let Some(end_rel) = s[start..].find('>') {
            s.replace_range(start..=start + end_rel, "");
        } else {
            break;
        }
    }
    s.replace('\n', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_calendar_season(raw: &str) -> String {
    let tail = raw.strip_prefix("CST_").unwrap_or(raw);
    if tail.is_empty() {
        return String::new();
    }
    let low = tail.to_ascii_lowercase();
    let mut chars = low.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn normalize_shouted(s: &str) -> String {
    if s.chars().any(|c| c.is_ascii_alphabetic()) && s == s.to_ascii_uppercase() {
        title_case(s)
    } else {
        s.to_owned()
    }
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let low = w.to_ascii_lowercase();
            let mut ch = low.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn split_camel_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if let Some(p) = prev
            && (p.is_ascii_lowercase() || p.is_ascii_digit())
            && c.is_ascii_uppercase()
        {
            out.push(' ');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Readable tail of a Lotus path: `.../SeasonDailyAimGlide` -> `"Season Daily Aim Glide"`.
pub fn prettify_path_slug(value: &str) -> String {
    let tail = value.rsplit('/').next().unwrap_or(value);
    let stripped = tail
        .strip_suffix("StoreItems")
        .or_else(|| tail.strip_suffix("StoreItem"))
        .unwrap_or(tail);
    let mut out = String::with_capacity(stripped.len() + 6);
    let mut prev: Option<char> = None;
    for c in stripped.chars() {
        if let Some(p) = prev {
            let boundary = ((p.is_ascii_lowercase() || p.is_ascii_digit())
                && c.is_ascii_uppercase())
                || (p.is_ascii_alphabetic() && c.is_ascii_digit())
                || (p.is_ascii_digit() && c.is_ascii_alphabetic());
            if boundary {
                out.push(' ');
            }
        }
        out.push(if c == '_' { ' ' } else { c });
        prev = Some(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn humanize_boss(raw: &str) -> String {
    let tail = raw.strip_prefix("SORTIE_BOSS_").unwrap_or(raw);
    if tail.is_empty() {
        return String::new();
    }
    title_case(&tail.replace('_', " "))
}

fn humanize_faction(raw: &str) -> String {
    match raw {
        "FC_GRINEER" => "Grineer".to_owned(),
        "FC_CORPUS" => "Corpus".to_owned(),
        "FC_INFESTATION" => "Infested".to_owned(),
        "FC_OROKIN" | "FC_CORRUPTED" => "Corrupted".to_owned(),
        "FC_SENTIENT" => "Sentient".to_owned(),
        "FC_NARMER" => "Narmer".to_owned(),
        "FC_MITW" => "The Murmur".to_owned(),
        "FC_SCALDRA" => "Scaldra".to_owned(),
        "FC_TECHROT" => "Techrot".to_owned(),
        other => title_case(&other.strip_prefix("FC_").unwrap_or(other).replace('_', " ")),
    }
}

fn humanize_sortie_modifier(raw: &str) -> String {
    match raw {
        "SORTIE_MODIFIER_ARMOR" => "Enhanced Enemy Armor".to_owned(),
        "SORTIE_MODIFIER_SHIELDS" => "Augmented Enemy Shields".to_owned(),
        "SORTIE_MODIFIER_HEALTH" => "Enhanced Enemy Health".to_owned(),
        "SORTIE_MODIFIER_EXIMUS" => "Eximus Stronghold".to_owned(),
        "SORTIE_MODIFIER_LOW_ENERGY" => "Energy Reduction".to_owned(),
        "SORTIE_MODIFIER_LOW_GRAVITY" => "Low Gravity".to_owned(),
        "SORTIE_MODIFIER_HIGH_GRAVITY" => "High Gravity".to_owned(),
        "SORTIE_MODIFIER_RADIATION" => "Enemy Elemental Enhancement: Radiation".to_owned(),
        "SORTIE_MODIFIER_VIRAL" => "Enemy Elemental Enhancement: Viral".to_owned(),
        "SORTIE_MODIFIER_CORROSIVE" => "Enemy Elemental Enhancement: Corrosive".to_owned(),
        "SORTIE_MODIFIER_MAGNETIC" => "Enemy Elemental Enhancement: Magnetic".to_owned(),
        "SORTIE_MODIFIER_GAS" => "Enemy Elemental Enhancement: Gas".to_owned(),
        "SORTIE_MODIFIER_EXPLOSION" => "Enemy Elemental Enhancement: Blast".to_owned(),
        "SORTIE_MODIFIER_FIRE" => "Enemy Elemental Enhancement: Heat".to_owned(),
        "SORTIE_MODIFIER_FREEZE" => "Enemy Elemental Enhancement: Cold".to_owned(),
        "SORTIE_MODIFIER_ELECTRICITY" => "Enemy Elemental Enhancement: Electricity".to_owned(),
        "SORTIE_MODIFIER_POISON" => "Enemy Elemental Enhancement: Toxin".to_owned(),
        "SORTIE_MODIFIER_IMPACT" => "Enemy Physical Enhancement: Impact".to_owned(),
        "SORTIE_MODIFIER_PUNCTURE" => "Enemy Physical Enhancement: Puncture".to_owned(),
        "SORTIE_MODIFIER_SLASH" => "Enemy Physical Enhancement: Slash".to_owned(),
        "SORTIE_MODIFIER_SECONDARY_ONLY" => "Secondary Only".to_owned(),
        "SORTIE_MODIFIER_RIFLE_ONLY" => "Assault Rifle Only".to_owned(),
        "SORTIE_MODIFIER_SHOTGUN_ONLY" => "Shotgun Only".to_owned(),
        "SORTIE_MODIFIER_SNIPER_ONLY" => "Sniper Only".to_owned(),
        "SORTIE_MODIFIER_BOW_ONLY" => "Bow Only".to_owned(),
        "SORTIE_MODIFIER_MELEE_ONLY" => "Melee Only".to_owned(),
        "SORTIE_MODIFIER_HAZARD_RADIATION" => "Radiation Hazard".to_owned(),
        "SORTIE_MODIFIER_HAZARD_MAGNETIC" => "Magnetic Anomaly".to_owned(),
        "SORTIE_MODIFIER_HAZARD_FIRE" => "Fire Hazard".to_owned(),
        "SORTIE_MODIFIER_HAZARD_ICE" | "SORTIE_MODIFIER_HAZARD_COLD" => {
            "Cryogenic Leakage".to_owned()
        }
        "SORTIE_MODIFIER_HAZARD_ELECTRICITY" => "Electromagnetic Anomalies".to_owned(),
        "SORTIE_MODIFIER_HAZARD_FOG" => "Dense Fog".to_owned(),
        other => title_case(
            &other
                .strip_prefix("SORTIE_MODIFIER_")
                .unwrap_or(other)
                .replace('_', " "),
        ),
    }
}

fn extract_de_invasion_reward(val: Option<&Value>) -> Option<String> {
    let v = val?;
    // DE sometimes encodes empty AttackerReward as `[]` and populated ones as `{ "countedItems": [...] }`.
    let items = v.get("countedItems")?.as_array()?;
    let parts: Vec<String> = items
        .iter()
        .filter_map(|it| {
            let raw = it.get("ItemType").and_then(Value::as_str)?;
            let norm = InternalPath::normalize_lossy(raw);
            let name = prettify_path_slug(norm.as_str());
            let cnt = it.get("ItemCount").and_then(Value::as_i64).unwrap_or(1);
            Some(if cnt > 1 {
                format!("{cnt}x {name}")
            } else {
                name
            })
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn is_high_value_reward(reward: Option<&str>) -> bool {
    let Some(r) = reward else {
        return false;
    };
    let lower = r.to_ascii_lowercase();
    lower.contains("reactor")
        || lower.contains("catalyst")
        || lower.contains("forma")
        || lower.contains("exilus")
}

fn map_void_tier(raw: &str) -> &'static str {
    match raw.strip_suffix("Hard").unwrap_or(raw) {
        "VoidT2" => "Meso",
        "VoidT3" => "Neo",
        "VoidT4" => "Axi",
        "VoidT5" => "Requiem",
        "VoidT6" => "Omnia",
        _ => "Lith",
    }
}

/// Humanize DE internal `MT_*` mission type codes into official Warframe mission names.
pub fn humanize_de_mission_type(raw: &str) -> String {
    match raw {
        "MT_SURVIVAL" => "Survival".to_owned(),
        "MT_DEFENSE" => "Defense".to_owned(),
        "MT_MOBILE_DEFENSE" => "Mobile Defense".to_owned(),
        "MT_CAPTURE" => "Capture".to_owned(),
        "MT_EXTERMINATION" => "Exterminate".to_owned(),
        "MT_SABOTAGE" => "Sabotage".to_owned(),
        "MT_RESCUE" => "Rescue".to_owned(),
        "MT_INTEL" => "Spy".to_owned(),
        "MT_TERRITORY" => "Interception".to_owned(),
        "MT_EXCAVATE" => "Excavation".to_owned(),
        "MT_ARTIFACT" => "Disruption".to_owned(),
        "MT_ASSASSINATION" => "Assassination".to_owned(),
        "MT_HIVE" => "Hive".to_owned(),
        "MT_RETRIEVAL" | "MT_CONVOY_DEFENSE" => "Hijack".to_owned(),
        "MT_EVACUATION" => "Defection".to_owned(),
        "MT_ASSAULT" => "Assault".to_owned(),
        "MT_PURIFY" => "Infested Salvage".to_owned(),
        "MT_CORRUPTION" => "Void Flood".to_owned(),
        "MT_VOID_CASCADE" => "Void Cascade".to_owned(),
        "MT_ARMAGEDDON" => "Void Armageddon".to_owned(),
        "MT_ALCHEMY" => "Alchemy".to_owned(),
        "MT_SHRINE_DEFENSE" => "Shrine Defense".to_owned(),
        "MT_ARENA" => "Arena".to_owned(),
        "MT_RACE" => "Rush".to_owned(),
        "MT_LANDSCAPE" => "Free Roam".to_owned(),
        other => title_case(&other.strip_prefix("MT_").unwrap_or(other).replace('_', " ")),
    }
}

fn resolve_de_node(raw: &str, sol_nodes: &HashMap<String, (String, String)>) -> (String, String) {
    if let Some((name, enemy)) = sol_nodes.get(raw) {
        return (name.clone(), enemy.clone());
    }
    let fallback = match raw {
        "MercuryHUB" => "Larunda Relay (Mercury)".to_owned(),
        "VenusHUB" => "Vesper Relay (Venus)".to_owned(),
        "EarthHUB" => "Strata Relay (Earth)".to_owned(),
        "SaturnHUB" => "Kronia Relay (Saturn)".to_owned(),
        "EuropaHUB" => "Leonov Relay (Europa)".to_owned(),
        "PlutoHUB" => "Orcus Relay (Pluto)".to_owned(),
        "ErisHUB" => "Kuiper Relay (Eris)".to_owned(),
        "IronWake" => "Iron Wake (Earth)".to_owned(),
        "MarooBazaar" => "Maroo's Bazaar (Mars)".to_owned(),
        "TauNode155" => "Perita Defense (1999)".to_owned(),
        "TauNode156" => "Höllvania (1999)".to_owned(),
        other => other.to_owned(),
    };
    (fallback, String::new())
}

/// Convert an active live Baro Ki'Teer manifest into a persistent `BaroVisit` for `user.db`.
pub fn extract_active_baro_visit(baro: Option<&BaroLiveState>) -> Option<BaroVisit> {
    let state = baro?;
    if !state.active || state.inventory.is_empty() {
        return None;
    }
    Some(BaroVisit {
        visit_id: format!("live-{}", state.activation_ms / 1_000),
        arrived_at_ms: state.activation_ms as i64,
        departed_at_ms: Some(state.expiry_ms as i64),
        relay_location: Some(state.location.clone()),
        source: "live".to_owned(),
        items: state
            .inventory
            .iter()
            .map(|it| BaroVisitItem {
                internal_path: it.internal_path.clone(),
                item_name: it.item_name.clone(),
                ducats: Some(it.ducats),
                credits: Some(it.credits),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn merges_sortie_archon_alerts_nightwave_circuit_descents_calendar_and_varzia() {
        let now_ms: u64 = 1_787_572_800_000;
        let future = (now_ms + 86_400_000).to_string();
        let past = (now_ms - 86_400_000).to_string();
        let doc = json!({
            "Sorties": [{
                "_id": { "$oid": "sortie1" },
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "Boss": "SORTIE_BOSS_INFALAD",
                "Variants": [{
                    "missionType": "MT_SURVIVAL",
                    "modifierType": "SORTIE_MODIFIER_EXIMUS",
                    "node": "SolNode1"
                }]
            }],
            "LiteSorties": [{
                "_id": { "$oid": "archon1" },
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "Boss": "SORTIE_BOSS_BOREAL",
                "Missions": [{ "missionType": "MT_EXTERMINATION", "node": "SolNode1" }]
            }],
            "Alerts": [{
                "_id": { "$oid": "alert1" },
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "MissionInfo": {
                    "location": "SolNode1",
                    "missionType": "MT_DEFENSE",
                    "faction": "FC_GRINEER",
                    "minEnemyLevel": 10,
                    "maxEnemyLevel": 15,
                    "missionReward": {
                        "credits": 10_000,
                        "countedItems": [{ "ItemType": "/Lotus/StoreItems/Types/Items/CalibanSystems", "ItemCount": 1 }]
                    }
                }
            }],
            "SeasonInfo": {
                "Season": 18,
                "Phase": 0,
                "AffiliationTag": "RadioLegionIntermission18Syndicate",
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "ActiveChallenges": [{
                    "_id": { "$oid": "nw1" },
                    "Daily": true,
                    "Activation": { "$date": { "$numberLong": past } },
                    "Expiry": { "$date": { "$numberLong": future } },
                    "Challenge": "/Lotus/Types/Challenges/Seasons/Daily/SeasonDailyScan"
                }]
            },
            "EndlessXpChoices": [
                { "Category": "EXC_NORMAL", "Choices": ["Ash", "Frost", "Nyx"] },
                { "Category": "EXC_HARD", "Choices": ["Zylok", "Sibear"] }
            ],
            "Descents": [{
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } }
            }],
            "KnownCalendarSeasons": [{
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "Season": "CST_WINTER",
                "Days": [{
                    "day": 236,
                    "events": [
                        { "challenge": "/Lotus/Types/Challenges/Seasons/Daily/SeasonDailyScan" },
                        { "reward": "/Lotus/StoreItems/Types/Items/Forma" },
                        { "upgrade": "/Lotus/Upgrades/Calendar/OverclockPerk" }
                    ]
                }]
            }],
            "PrimeVaultTraders": [{
                "Activation": { "$date": { "$numberLong": past } },
                "Expiry": { "$date": { "$numberLong": future } },
                "Node": "MarooBazaar",
                "Manifest": [{ "ItemType": "/Lotus/StoreItems/Powersuits/Ash/AshPrime" }]
            }]
        });

        let ch_json = br#"{"/Lotus/Types/Challenges/Seasons/Daily/SeasonDailyScan":{"name":"/Lotus/Language/Ch_Name","requiredCount":15,"standing":1000}}"#;
        let dict_json = br#"{"/Lotus/Language/Ch_Name":"Researcher","/Lotus/Language/Ch_Description":"Scan |COUNT| Objects or Enemies."}"#;
        let cd = ChallengeDictCache::from_raw_json(ch_json, dict_json);

        let mut sol = HashMap::new();
        sol.insert(
            "SolNode1".to_owned(),
            ("Cambria (Earth)".to_owned(), "Grineer".to_owned()),
        );

        let mut snap = offline_world_state(now_ms);
        merge_de_worldstate(&mut snap, &doc, now_ms, &sol, Some(&cd));

        let sortie = snap.sortie.expect("sortie");
        assert_eq!(sortie.id, "sortie1");
        assert_eq!(sortie.boss, "Infalad");
        assert_eq!(
            sortie.missions[0],
            "Survival - Cambria (Earth) - Eximus Stronghold"
        );

        let archon = snap.archon_hunt.expect("archon");
        assert_eq!(archon.id, "archon1");
        assert_eq!(archon.boss, "Boreal");
        assert_eq!(archon.shard_color, "Azure");
        assert_eq!(archon.missions[0], "Exterminate - Cambria (Earth)");

        assert_eq!(snap.alerts.len(), 1);
        assert_eq!(snap.alerts[0].id, "alert1");
        assert_eq!(snap.alerts[0].mission, "Defense");
        assert_eq!(snap.alerts[0].node, "Cambria (Earth)");

        let nw = snap.nightwave.expect("nightwave");
        assert_eq!(nw.affiliation_tag, "RadioLegionIntermission18Syndicate");
        assert_eq!(nw.active_acts[0].title, "Researcher");
        assert_eq!(nw.active_acts[0].description, "Scan 15 Objects or Enemies.");
        assert_eq!(nw.active_acts[0].required_count, 15);
        assert_eq!(nw.active_acts[0].challenge_name, "SeasonDailyScan");

        let circuit = snap.circuit.expect("circuit");
        assert_eq!(circuit.normal_warframes, vec!["Ash", "Frost", "Nyx"]);
        assert_eq!(circuit.steel_path_incarnons, vec!["Zylok", "Sibear"]);

        assert!(snap.descents.is_some());
        let cal = snap.calendar_season.expect("calendar");
        assert_eq!(cal.season, "Winter");
        assert_eq!(cal.days.len(), 1);
        assert_eq!(cal.days[0].events.len(), 3);

        let varzia = snap.varzia.expect("varzia");
        assert!(varzia.active);
        assert_eq!(varzia.inventory.len(), 1);
    }

    #[test]
    fn parse_iso8601_utc_ms_parses_warframestat_timestamps() {
        assert_eq!(
            parse_iso8601_utc_ms("2026-12-14T00:00:00.000Z"),
            Some(1_797_206_400_000)
        );
        assert_eq!(
            parse_iso8601_utc_ms("2026-12-21T00:00:00.000Z"),
            Some(1_797_811_200_000)
        );
        assert_eq!(
            parse_iso8601_utc_ms("2026-12-14T17:00:00Z"),
            Some(1_797_267_600_000)
        );
        assert_eq!(parse_iso8601_utc_ms("not-a-timestamp"), None);
    }

    #[tokio::test]
    async fn warframestat_fallback_populates_archon_hunt_and_sortie_oids() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = tokio::spawn(async move {
            for _ in 0..8 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, body) = match path {
                    "/de/worldState.php" => ("503 Service Unavailable", "{}"),
                    "/ws/voidTrader" => (
                        "200 OK",
                        r#"{"active":false,"location":"Relay","inventory":[]}"#,
                    ),
                    "/ws/invasions" => ("200 OK", "[]"),
                    "/ws/sortie" => (
                        "200 OK",
                        r#"{
                            "id":"6b201d0fb1293d353c2472d1",
                            "activation":"2026-12-14T17:00:00.000Z",
                            "expiry":"2026-12-15T17:00:00.000Z",
                            "boss":"Mutalist Alad V",
                            "faction":"Infestation",
                            "variants":[{"missionType":"Spy","node":"Callisto (Jupiter)","modifier":"Radiation Hazard"}]
                        }"#,
                    ),
                    "/ws/archonHunt" => (
                        "200 OK",
                        r#"{
                            "id":"6b1f2dfe7de1d337aaf80f3c",
                            "activation":"2026-12-14T00:00:00.000Z",
                            "expiry":"2026-12-21T00:00:00.000Z",
                            "boss":"Archon Boreal",
                            "missions":[{"type":"Mobile Defense","node":"Everest (Earth)"}]
                        }"#,
                    ),
                    _ => ("404 Not Found", "{}"),
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let client = WorldStateClient::new(
            WorldStateEndpoints {
                de_worldstate_url: format!("http://{addr}/de/worldState.php"),
                warframestat_base: format!("http://{addr}/ws"),
                bounty_cycle_url: String::new(),
                sol_nodes_url: String::new(),
                public_export_plus_base: String::new(),
            },
            Arc::new(crate::FakeClock::new(1_797_291_477_000)),
        )
        .expect("client");

        let (snap, _) = client.fetch().await.expect("fallback fetch");
        assert_eq!(snap.source, "warframestat-fallback");
        let archon = snap.archon_hunt.expect("archon_hunt populated on fallback");
        assert_eq!(archon.id, "6b1f2dfe7de1d337aaf80f3c");
        assert_eq!(archon.boss, "Boreal");
        assert_eq!(archon.shard_color, "Azure");
        assert_eq!(archon.expiry_ms, 1_797_811_200_000);
        assert_eq!(archon.missions, vec!["Mobile Defense - Everest (Earth)"]);

        let sortie = snap.sortie.expect("sortie populated on fallback");
        assert_eq!(sortie.id, "6b201d0fb1293d353c2472d1");
        assert_eq!(sortie.boss, "Mutalist Alad V");
        assert_eq!(sortie.expiry_ms, 1_797_354_000_000);
        assert_eq!(
            sortie.missions,
            vec!["Spy - Callisto (Jupiter) - Radiation Hazard"]
        );

        server.abort();
    }

    #[test]
    fn merges_live_cetus_and_cambion_cycles_from_syndicate_missions() {
        let now_ms: u64 = 1_797_861_201_409;
        let sol = HashMap::new();

        // Day case: 128 min left until bounty expiry (> 50 min night window).
        let day_bounty_expiry = now_ms + 128 * 60_000;
        let doc_day = json!({
            "SyndicateMissions": [
                {
                    "Tag": "SolarisSyndicate",
                    "Expiry": { "$date": { "$numberLong": (now_ms + 10 * 60_000).to_string() } }
                },
                {
                    "Tag": "CetusSyndicate",
                    "Expiry": { "$date": { "$numberLong": day_bounty_expiry.to_string() } }
                }
            ]
        });
        let mut snap_day = offline_world_state(now_ms);
        merge_de_worldstate(&mut snap_day, &doc_day, now_ms, &sol, None);
        let cetus_day = snap_day
            .cycles
            .iter()
            .find(|c| c.id == "cetus")
            .expect("cetus");
        let cambion_day = snap_day
            .cycles
            .iter()
            .find(|c| c.id == "cambion")
            .expect("cambion");
        assert_eq!(cetus_day.label, "Cetus / Earth");
        assert_eq!(cetus_day.state, "Day");
        assert_eq!(cetus_day.expiry_ms, day_bounty_expiry - 50 * 60_000);
        assert!(snap_day.cycles.iter().all(|c| c.id != "earth"));
        assert_eq!(cambion_day.state, "Fass");
        assert_eq!(cambion_day.expiry_ms, cetus_day.expiry_ms);

        // Night case: 20 min left until bounty expiry (<= 50 min night window).
        let night_bounty_expiry = now_ms + 20 * 60_000;
        let doc_night = json!({
            "SyndicateMissions": [{
                "Tag": "CetusSyndicate",
                "Expiry": { "$date": { "$numberLong": night_bounty_expiry.to_string() } }
            }]
        });
        let mut snap_night = offline_world_state(now_ms);
        merge_de_worldstate(&mut snap_night, &doc_night, now_ms, &sol, None);
        let cetus_night = snap_night
            .cycles
            .iter()
            .find(|c| c.id == "cetus")
            .expect("cetus");
        let cambion_night = snap_night
            .cycles
            .iter()
            .find(|c| c.id == "cambion")
            .expect("cambion");
        assert_eq!(cetus_night.state, "Night");
        assert_eq!(cetus_night.expiry_ms, night_bounty_expiry);
        assert_eq!(cambion_night.state, "Vome");
        assert_eq!(cambion_night.expiry_ms, night_bounty_expiry);
    }
}
