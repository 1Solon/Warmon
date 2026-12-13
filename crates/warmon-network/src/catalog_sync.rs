//! Direct upstream catalog sync (`CatalogSyncClient`):
//! - DE Public Export (`index_{lang}.txt.lzma` with LZMA `[5..13]` EOS header patch + control-char scrub)
//! - WFCD Drops (`drops.warframestat.us/data/info.json` -> `all.json`)
//! - WFCD Relics (`@wfcd/items@latest` with `vaulted && drops.is_empty()` patch)
//! - `browse.wf/arbys.txt` (conditional `If-None-Match`)
//! - Official Warframe Wiki (`wiki.warframe.com/w/... ?action=raw` for Coda/Tenet/Nightwave/Baro)

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, ETAG, IF_NONE_MATCH};
use serde_json::Value;
use warmon_domain::{
    ArbiScheduleEntry, BaroVisit, BaroVisitItem, CatalogRelic, DropSource, GameDataLocale,
    InternalPath, MarketSlug, RelicReward, VendorWeaponOffering,
};

use crate::{Clock, NetworkError, SystemClock};

pub const WARMON_USER_AGENT: &str = "WarMon/0.1.0 (+https://github.com/warmon-app/warmon)";

#[derive(Debug, Clone)]
pub struct CatalogEndpoints {
    pub de_origin_base: String,
    pub wfcd_drops_base: String,
    pub wfcd_items_base: String,
    pub browse_wf_base: String,
    pub wiki_base: String,
    pub wfm_base: String,
}

impl Default for CatalogEndpoints {
    fn default() -> Self {
        Self {
            de_origin_base: "https://origin.warframe.com/PublicExport".to_owned(),
            wfcd_drops_base: "https://drops.warframestat.us/data".to_owned(),
            wfcd_items_base: "https://cdn.jsdelivr.net/npm/@wfcd/items@latest".to_owned(),
            browse_wf_base: "https://browse.wf".to_owned(),
            wiki_base: "https://wiki.warframe.com".to_owned(),
            wfm_base: "https://api.warframe.market".to_owned(),
        }
    }
}

/// Patch DE Public Export LZMA-Alone header bytes `[5..13]` to `0xFFFFFFFFFFFFFFFF` (EOS streaming)
/// and decompress into raw UTF-8 bytes.
pub fn decompress_de_lzma(raw: &[u8]) -> Result<Vec<u8>, NetworkError> {
    if raw.len() < 14 {
        return Err(NetworkError::Upstream {
            status: 200,
            message: format!("DE LZMA payload too short ({} bytes)", raw.len()),
        });
    }
    let mut patched = raw.to_vec();
    patched[5..13].fill(0xFF);
    let mut input = Cursor::new(patched);
    let mut output = Vec::new();
    lzma_rs::lzma_decompress(&mut input, &mut output).map_err(|e| NetworkError::Upstream {
        status: 200,
        message: format!("DE LZMA decompress failed: {e}"),
    })?;
    Ok(output)
}

/// Replace raw ASCII control bytes `< 0x20` (except `\t`, `\n`, `\r`) with spaces before `serde_json`.
pub fn scrub_de_control_chars(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            let code = c as u32;
            if code < 0x20 && c != '\t' && c != '\n' && c != '\r' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// Parse WFCD `Relics.json` applying the vaulted-flag fix (`vaulted && drops.is_empty()`).
pub fn parse_wfcd_relics(raw_json: &str) -> Result<Vec<CatalogRelic>, NetworkError> {
    let entries: Vec<Value> = serde_json::from_str(raw_json)?;
    let mut out = Vec::new();
    for entry in entries {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let unique = entry
            .get("uniqueName")
            .and_then(Value::as_str)
            .unwrap_or(name);
        let Ok(relic_path) = InternalPath::normalize(unique) else {
            continue;
        };

        // Parse tier & code from `"Lith A1 Intact"` or `"Lith A1 Relic"`.
        let mut parts = name.split_whitespace();
        let tier = parts.next().unwrap_or("Lith").to_owned();
        let code = parts.next().unwrap_or("A1").to_owned();
        let base_name = format!("{tier} {code} Relic");

        let drops_empty = entry
            .get("drops")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty);
        let raw_vaulted = entry
            .get("vaulted")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // Spec invariant: apply vaulted-flag fix (`vaulted && drops.is_empty()`).
        let vaulted = raw_vaulted && drops_empty;

        let slug_candidate = base_name.to_ascii_lowercase().replace(' ', "_");
        let market_slug = MarketSlug::new(&slug_candidate).ok();

        let rewards = entry
            .get("rewards")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|r| {
                        let item_name = r
                            .pointer("/item/name")
                            .or_else(|| r.get("itemName"))
                            .and_then(Value::as_str)?;
                        let rarity = r.get("rarity").and_then(Value::as_str).unwrap_or("Common");
                        let chance_pct = r.get("chance").and_then(Value::as_f64).unwrap_or(0.0);
                        let chance_intact = if chance_pct > 1.0 {
                            chance_pct / 100.0
                        } else {
                            chance_pct
                        };
                        let rew_path = r
                            .pointer("/item/uniqueName")
                            .and_then(Value::as_str)
                            .and_then(|u| InternalPath::normalize(u).ok());
                        let rew_slug =
                            MarketSlug::new(&item_name.to_ascii_lowercase().replace(' ', "_")).ok();
                        let ducats = r.get("ducats").and_then(Value::as_i64).map(|d| d as i32);
                        Some(RelicReward {
                            reward_name: item_name.to_owned(),
                            reward_internal_path: rew_path,
                            reward_market_slug: rew_slug,
                            rarity: rarity.to_owned(),
                            chance_intact,
                            ducats,
                        })
                    })
                    .collect()
            });

        out.push(CatalogRelic {
            relic_path,
            tier,
            code,
            name_en: base_name,
            market_slug,
            vaulted,
            rewards,
        });
    }
    Ok(out)
}

/// Parse `browse.wf/arbys.txt` lines (`<epoch_sec>,<node_id>`).
pub fn parse_arbi_schedule_txt(text: &str) -> Vec<ArbiScheduleEntry> {
    text.lines()
        .filter_map(|line| {
            let (ts, node) = line.trim().split_once(',')?;
            let epoch_sec: i64 = ts.parse().ok()?;
            let node_id = node.trim();
            if node_id.is_empty() {
                return None;
            }
            Some(ArbiScheduleEntry {
                epoch_sec,
                node_id: node_id.to_owned(),
            })
        })
        .collect()
}

/// Parse official Warframe Wiki raw wikitext for Coda/Tenet Ergo Glast vendor weapons.
pub fn parse_wiki_vendor_weapons(raw_wikitext: &str, vendor: &str) -> Vec<VendorWeaponOffering> {
    let mut out = Vec::new();
    for line in raw_wikitext.lines() {
        let trimmed = line.trim();
        // Match lines like `| Tenet Grigori || Heat || 42%` or `{{VendorItem|Tenet Exec|Toxin|51}}`.
        if trimmed.contains('%') && (trimmed.contains("Tenet ") || trimmed.contains("Coda ")) {
            let cleaned = trimmed.replace(['|', '{', '}', '[', ']'], " ");
            let tokens: Vec<&str> = cleaned.split_whitespace().collect();
            if let Some(pos) = tokens.iter().position(|t| *t == "Tenet" || *t == "Coda")
                && pos + 1 < tokens.len()
            {
                let weapon_name = format!("{} {}", tokens[pos], tokens[pos + 1]);
                let element = [
                    "Impact",
                    "Heat",
                    "Cold",
                    "Electricity",
                    "Toxin",
                    "Magnetic",
                    "Radiation",
                ]
                .iter()
                .find(|el| trimmed.contains(**el))
                .copied()
                .unwrap_or("Unknown");
                let bonus_pct = tokens
                    .iter()
                    .find_map(|t| t.trim_end_matches('%').parse::<i32>().ok())
                    .filter(|p| (25..=60).contains(p))
                    .unwrap_or(25);
                out.push(VendorWeaponOffering {
                    weapon_name,
                    element: element.to_owned(),
                    bonus_pct,
                    vendor: vendor.to_owned(),
                });
            }
        }
    }
    out
}

/// Parse official Warframe Wiki raw wikitext for historical Baro Ki'Teer trades.
pub fn parse_wiki_baro_trades(raw_wikitext: &str) -> Vec<BaroVisit> {
    let mut visits = Vec::new();
    let mut current_visit: Option<BaroVisit> = None;

    for line in raw_wikitext.lines() {
        let trimmed = line.trim();
        if let Some(date) = trimmed
            .strip_prefix("===")
            .and_then(|s| s.strip_suffix("==="))
            .map(str::trim)
            && date.len() >= 10
            && date.as_bytes()[4] == b'-'
        {
            if let Some(v) = current_visit.take()
                && !v.items.is_empty()
            {
                visits.push(v);
            }
            let arrived_at_ms = parse_iso_date_utc_ms(&date[..10]).unwrap_or(0);
            current_visit = Some(BaroVisit {
                visit_id: format!("wiki-{}", &date[..10]),
                arrived_at_ms,
                departed_at_ms: Some(arrived_at_ms + 48 * 3_600 * 1_000),
                relay_location: None,
                source: "wiki".to_owned(),
                items: Vec::new(),
            });
            continue;
        }
        if let Some(visit) = current_visit.as_mut()
            && trimmed.starts_with('|')
            && trimmed.contains("||")
        {
            let cols: Vec<&str> = trimmed
                .trim_start_matches('|')
                .split("||")
                .map(|c| c.trim().trim_matches(|ch| ch == '[' || ch == ']'))
                .collect();
            if !cols.is_empty() && !cols[0].is_empty() {
                let item_name = cols[0].to_owned();
                let ducats = cols
                    .get(1)
                    .and_then(|s| s.replace(',', "").parse::<i32>().ok());
                let credits = cols
                    .get(2)
                    .and_then(|s| s.replace(',', "").parse::<i64>().ok());
                let slug_path = format!("/Lotus/BaroWiki/{}", item_name.replace(' ', ""));
                visit.items.push(BaroVisitItem {
                    internal_path: InternalPath::normalize_lossy(&slug_path),
                    item_name,
                    ducats,
                    credits,
                });
            }
        }
    }
    if let Some(v) = current_visit
        && !v.items.is_empty()
    {
        visits.push(v);
    }
    visits
}

fn parse_iso_date_utc_ms(date: &str) -> Option<i64> {
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    // Howard Hinnant civil-from-days inverse algorithm.
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_adj + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 * 1_000)
}

/// Direct standalone upstream catalog synchronization client.
#[derive(Clone)]
pub struct CatalogSyncClient {
    http: reqwest::Client,
    endpoints: CatalogEndpoints,
    clock: Arc<dyn Clock>,
}

impl CatalogSyncClient {
    pub fn new(endpoints: CatalogEndpoints, clock: Arc<dyn Clock>) -> Result<Self, NetworkError> {
        let http = reqwest::Client::builder()
            .user_agent(WARMON_USER_AGENT)
            .timeout(Duration::from_secs(45))
            .build()?;
        Ok(Self {
            http,
            endpoints,
            clock,
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(CatalogEndpoints::default(), Arc::new(SystemClock))
    }

    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Fetch DE Public Export `index_{lang}.txt.lzma` conditionally via `If-None-Match`.
    /// Returns `Ok(None)` on HTTP `304 Not Modified`.
    pub async fn fetch_de_index(
        &self,
        locale: GameDataLocale,
        etag: Option<&str>,
    ) -> Result<Option<(Vec<String>, Option<String>)>, NetworkError> {
        let url = format!(
            "{}/index_{}.txt.lzma",
            self.endpoints.de_origin_base.trim_end_matches('/'),
            locale.de_code()
        );
        let mut req = self.http.get(&url);
        if let Some(tag) = etag {
            req = req.header(IF_NONE_MATCH, tag);
        }
        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: format!("DE Public Export index fetch failed for {url}"),
            });
        }
        let next_etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let compressed = resp.bytes().await?;
        let raw = decompress_de_lzma(&compressed)?;
        let text = String::from_utf8_lossy(&raw);
        let manifests: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        Ok(Some((manifests, next_etag)))
    }

    /// Fetch and scrub a single DE Public Export JSON manifest.
    pub async fn fetch_de_manifest_json(&self, manifest_name: &str) -> Result<Value, NetworkError> {
        let url = format!(
            "{}/Manifest/{manifest_name}",
            self.endpoints.de_origin_base.trim_end_matches('/')
        );
        let resp = self.http.get(&url).send().await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: format!("DE manifest fetch failed: {manifest_name}"),
            });
        }
        let text = resp.text().await?;
        let scrubbed = scrub_de_control_chars(&text);
        let parsed: Value = serde_json::from_str(&scrubbed)?;
        Ok(parsed)
    }

    /// Fetch WFCD drops if `info.json.hash` changed since `known_hash`.
    pub async fn fetch_wfcd_drops_if_changed(
        &self,
        known_hash: Option<&str>,
    ) -> Result<Option<(Vec<DropSource>, String)>, NetworkError> {
        let info_url = format!(
            "{}/info.json",
            self.endpoints.wfcd_drops_base.trim_end_matches('/')
        );
        let info: Value = self
            .http
            .get(&info_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let hash = info
            .get("hash")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !hash.is_empty() && known_hash == Some(hash.as_str()) {
            return Ok(None);
        }

        let all_url = format!(
            "{}/all.json",
            self.endpoints.wfcd_drops_base.trim_end_matches('/')
        );
        let all: Value = self
            .http
            .get(&all_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let drops = parse_wfcd_all_drops(&all);
        Ok(Some((drops, hash)))
    }

    /// Fetch WFCD `@wfcd/items` `Relics.json` if `package.json` version changed.
    pub async fn fetch_wfcd_relics_if_changed(
        &self,
        known_version: Option<&str>,
    ) -> Result<Option<(Vec<CatalogRelic>, String)>, NetworkError> {
        let pkg_url = format!(
            "{}/package.json",
            self.endpoints.wfcd_items_base.trim_end_matches('/')
        );
        let pkg: Value = self
            .http
            .get(&pkg_url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let version = pkg
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if !version.is_empty() && known_version == Some(version.as_str()) {
            return Ok(None);
        }

        let relics_url = format!(
            "{}/data/json/Relics.json",
            self.endpoints.wfcd_items_base.trim_end_matches('/')
        );
        let text = self
            .http
            .get(&relics_url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let relics = parse_wfcd_relics(&text)?;
        Ok(Some((relics, version)))
    }

    /// Fetch `browse.wf/arbys.txt` conditionally via `If-None-Match`.
    pub async fn fetch_arbi_schedule(
        &self,
        etag: Option<&str>,
    ) -> Result<Option<(Vec<ArbiScheduleEntry>, Option<String>)>, NetworkError> {
        let url = format!(
            "{}/arbys.txt",
            self.endpoints.browse_wf_base.trim_end_matches('/')
        );
        let mut req = self.http.get(&url);
        if let Some(tag) = etag {
            req = req.header(IF_NONE_MATCH, tag);
        }
        let resp = req.send().await?;
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: "browse.wf/arbys.txt fetch failed".to_owned(),
            });
        }
        let next_etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let text = resp.text().await?;
        Ok(Some((parse_arbi_schedule_txt(&text), next_etag)))
    }

    /// Fetch raw wikitext from official `wiki.warframe.com/w/<page>?action=raw`.
    pub async fn fetch_wiki_raw(&self, page: &str) -> Result<String, NetworkError> {
        let url = format!(
            "{}/w/{page}?action=raw",
            self.endpoints.wiki_base.trim_end_matches('/')
        );
        let resp = self
            .http
            .get(&url)
            .header(ACCEPT, "text/plain")
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: format!("wiki raw fetch failed for {page}"),
            });
        }
        Ok(resp.text().await?)
    }
}

fn parse_wfcd_all_drops(doc: &Value) -> Vec<DropSource> {
    let mut out = Vec::new();
    if let Some(missions) = doc.get("missionRewards").and_then(Value::as_object) {
        for (planet, nodes) in missions {
            let Some(nodes_obj) = nodes.as_object() else {
                continue;
            };
            for (node, info) in nodes_obj {
                let location = format!("{planet}/{node}");
                if let Some(rewards) = info.get("rewards") {
                    if let Some(arr) = rewards.as_array() {
                        push_drop_array(arr, "Mission", &location, None, &mut out);
                    } else if let Some(rots) = rewards.as_object() {
                        for (rot, arr_val) in rots {
                            if let Some(arr) = arr_val.as_array() {
                                push_drop_array(arr, "Mission", &location, Some(rot), &mut out);
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(enemies) = doc.get("enemyModTables").and_then(Value::as_array) {
        for enemy in enemies {
            let name = enemy
                .get("enemyName")
                .and_then(Value::as_str)
                .unwrap_or("Enemy");
            if let Some(mods) = enemy.get("mods").and_then(Value::as_array) {
                for m in mods {
                    if let Some(item_name) = m.get("modName").and_then(Value::as_str) {
                        let chance_pct = m.get("chance").and_then(Value::as_f64).unwrap_or(0.0);
                        out.push(DropSource {
                            item_name: item_name.to_owned(),
                            internal_path: None,
                            source_kind: "Enemy".to_owned(),
                            location: name.to_owned(),
                            rotation: None,
                            rarity: m
                                .get("rarity")
                                .and_then(Value::as_str)
                                .map(ToOwned::to_owned),
                            chance: if chance_pct > 1.0 {
                                chance_pct / 100.0
                            } else {
                                chance_pct
                            },
                        });
                    }
                }
            }
        }
    }
    out
}

fn push_drop_array(
    arr: &[Value],
    source_kind: &str,
    location: &str,
    rotation: Option<&str>,
    out: &mut Vec<DropSource>,
) {
    for item in arr {
        let Some(name) = item.get("itemName").and_then(Value::as_str) else {
            continue;
        };
        let chance_pct = item.get("chance").and_then(Value::as_f64).unwrap_or(0.0);
        out.push(DropSource {
            item_name: name.to_owned(),
            internal_path: None,
            source_kind: source_kind.to_owned(),
            location: location.to_owned(),
            rotation: rotation.map(ToOwned::to_owned),
            rarity: item
                .get("rarity")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            chance: if chance_pct > 1.0 {
                chance_pct / 100.0
            } else {
                chance_pct
            },
        });
    }
}
