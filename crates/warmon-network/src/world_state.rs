//! Standalone `WorldStateClient`:
//! - Primary: `api.warframe.com/cdn/worldState.php` (handling `text/html`, Mongo `$date.$numberLong`,
//!   scalar-vs-array normalization, `/Lotus/StoreItems/` stripping, expired Nightwave filtering)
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
    ArchonHunt, BaroLiveItem, BaroLiveState, BaroVisit, BaroVisitItem, DarvoDeal, InternalPath,
    Invasion, NightwaveAct, NightwaveState, SortieInfo, SyndicateBounty, VoidFissure,
    WorldStateSnapshot, offline_world_state,
};

use crate::catalog_sync::WARMON_USER_AGENT;
use crate::{Clock, NetworkError, SystemClock};

#[derive(Debug, Clone)]
pub struct WorldStateEndpoints {
    pub de_worldstate_url: String,
    pub bounty_cycle_url: String,
    pub warframestat_base: String,
    pub sol_nodes_url: String,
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

#[derive(Clone)]
pub struct WorldStateClient {
    http: reqwest::Client,
    endpoints: WorldStateEndpoints,
    clock: Arc<dyn Clock>,
    sol_nodes: Arc<RwLock<Option<SolNodeMap>>>,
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
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(WorldStateEndpoints::default(), Arc::new(SystemClock))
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
                merge_de_worldstate(&mut snap, &doc, now_ms, &sol_nodes);
            }
            Err(err) => {
                tracing::warn!(error = %err, "DE worldState.php failed; attempting warframestat.us fallback");
                self.merge_warframestat_fallback(&mut snap, now_ms).await?;
                "warframestat-fallback".clone_into(&mut snap.source);
            }
        }

        // Best-effort bounty cycle enrichment.
        if let Ok(bounties) = self.fetch_bounty_cycle().await
            && !bounties.is_empty()
        {
            snap.bounties = bounties;
        }

        let baro_visit = extract_active_baro_visit(snap.baro.as_ref());
        Ok((snap, baro_visit))
    }

    async fn load_sol_nodes_cached(&self) -> HashMap<String, (String, String)> {
        if let Some(existing) = self.sol_nodes.read().await.as_ref() {
            return existing.clone();
        }
        let mut parsed_map = HashMap::new();
        if !self.endpoints.sol_nodes_url.is_empty()
            && let Ok(resp) = self.http.get(&self.endpoints.sol_nodes_url).send().await
            && resp.status().is_success()
            && let Ok(doc) = resp.json::<Value>().await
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
        // DE serves `Content-Type: text/html`, so read text first and parse explicitly.
        let body = resp.text().await?;
        let parsed: Value = serde_json::from_str(&body)?;
        Ok(parsed)
    }

    async fn fetch_bounty_cycle(&self) -> Result<Vec<SyndicateBounty>, NetworkError> {
        let resp = self
            .http
            .get(&self.endpoints.bounty_cycle_url)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(Vec::new());
        }
        let doc: Value = resp.json().await?;
        let expiry_ms = doc
            .get("expiry")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| self.clock.now_ms() + 9_000_000);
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
        Ok(out)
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
        if let Ok(vt) = resp.json::<Value>().await {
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
            && let Ok(arr) = inv_resp.json::<Vec<Value>>().await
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

        Ok(())
    }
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

fn merge_de_worldstate(
    snap: &mut WorldStateSnapshot,
    doc: &Value,
    now_ms: u64,
    sol_nodes: &HashMap<String, (String, String)>,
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
                steel_path: m.get("Hard").and_then(Value::as_bool).unwrap_or(false),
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
                steel_path: false,
                is_storm: true,
                activation_ms: parse_de_date_ms(s.get("Activation")).unwrap_or(now_ms),
                expiry_ms,
            });
        }
    }
    snap.fissures = fissures;

    // 2. Baro Ki'Teer (`VoidTraders`) with `/Lotus/StoreItems/` normalization.
    if let Some(vt) = doc
        .get("VoidTraders")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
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
                        let path = InternalPath::normalize_lossy(raw_type);
                        let item_name = path
                            .as_str()
                            .rsplit('/')
                            .next()
                            .unwrap_or(path.as_str())
                            .to_owned();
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

    // 3. Darvo's Deal (`DailyDeals`).
    if let Some(deal) = doc
        .get("DailyDeals")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        let raw_item = deal
            .get("StoreItem")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let path = InternalPath::normalize(raw_item).ok();
        let name = path
            .as_ref()
            .and_then(|p| p.as_str().rsplit('/').next())
            .unwrap_or(raw_item)
            .to_owned();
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
            expiry_ms: parse_de_date_ms(deal.get("Expiry")).unwrap_or(now_ms),
        });
    }

    // 4. Nightwave (`SeasonInfo`) — strictly filter out expired challenges (`expiry_ms > now_ms`).
    if let Some(nw) = doc.get("SeasonInfo") {
        let expiry_ms = parse_de_date_ms(nw.get("Expiry")).unwrap_or(0);
        let active_acts = nw
            .get("ActiveChallenges")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|c| {
                        let c_exp = parse_de_date_ms(c.get("Expiry")).unwrap_or(0);
                        if c_exp <= now_ms {
                            return None;
                        }
                        let challenge_path = c.get("Challenge").and_then(Value::as_str)?;
                        let title = challenge_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(challenge_path)
                            .to_owned();
                        let is_daily = c.get("Daily").and_then(Value::as_bool).unwrap_or(false);
                        let is_elite = challenge_path.contains("Hard");
                        let standing = if is_daily {
                            1_000
                        } else if is_elite {
                            7_000
                        } else {
                            4_500
                        };
                        Some(NightwaveAct {
                            id: c
                                .pointer("/_id/$oid")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            title,
                            description: challenge_path.to_owned(),
                            standing,
                            is_daily,
                            is_elite,
                            expiry_ms: c_exp,
                        })
                    })
                    .collect()
            });
        snap.nightwave = Some(NightwaveState {
            season: nw.get("Season").and_then(Value::as_i64).unwrap_or(0) as i32,
            phase: nw.get("Phase").and_then(Value::as_i64).unwrap_or(0) as i32,
            expiry_ms,
            active_acts,
            cred_offerings: Vec::new(),
        });
    }

    // 5. Invasions (scalar-vs-array normalization on `AttackerReward` / `DefenderReward`).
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

    // 6. Sortie & Archon Hunt (`Sorties`, `LiteSorties`).
    if let Some(s) = doc
        .get("Sorties")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        let missions = s
            .get("Variants")
            .and_then(Value::as_array)
            .map_or_default(|v| {
                v.iter()
                    .filter_map(|m| {
                        Some(format!(
                            "{} ({})",
                            m.get("missionType").and_then(Value::as_str)?,
                            m.get("modifierType").and_then(Value::as_str).unwrap_or("")
                        ))
                    })
                    .collect()
            });
        snap.sortie = Some(SortieInfo {
            boss: s
                .get("Boss")
                .and_then(Value::as_str)
                .unwrap_or("Boss")
                .to_owned(),
            faction: String::new(),
            expiry_ms: parse_de_date_ms(s.get("Expiry")).unwrap_or(now_ms),
            missions,
        });
    }
    if let Some(ah) = doc
        .get("LiteSorties")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        let boss = ah
            .get("Boss")
            .and_then(Value::as_str)
            .unwrap_or("Archon")
            .to_owned();
        let shard_color = if boss.contains("BOREAL") {
            "Azure"
        } else if boss.contains("AMAR") {
            "Crimson"
        } else {
            "Amber"
        }
        .to_owned();
        let missions = ah
            .get("Missions")
            .and_then(Value::as_array)
            .map_or_default(|v| {
                v.iter()
                    .filter_map(|m| {
                        m.get("missionType")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned)
                    })
                    .collect()
            });
        snap.archon_hunt = Some(ArchonHunt {
            boss,
            shard_color,
            expiry_ms: parse_de_date_ms(ah.get("Expiry")).unwrap_or(now_ms),
            missions,
        });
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
            let name = norm.as_str().rsplit('/').next().unwrap_or(norm.as_str());
            let cnt = it.get("ItemCount").and_then(Value::as_i64).unwrap_or(1);
            Some(if cnt > 1 {
                format!("{cnt}x {name}")
            } else {
                name.to_owned()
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
    match raw {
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
        other => other
            .strip_prefix("MT_")
            .unwrap_or(other)
            .split('_')
            .filter(|w| !w.is_empty())
            .map(|w| {
                let low = w.to_ascii_lowercase();
                let mut ch = low.chars();
                match ch.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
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
