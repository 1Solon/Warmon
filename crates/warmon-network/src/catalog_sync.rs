//! Direct upstream catalog sync (`CatalogSyncClient`):
//! - DE Public Export (`index_{lang}.txt.lzma` with LZMA `[5..13]` EOS header patch + control-char scrub)
//! - WFCD Drops (`drops.warframestat.us/data/info.json` -> `all.json`)
//! - WFCD Relics (`@wfcd/items@latest` with `vaulted && drops.is_empty()` patch)
//! - `browse.wf/arbys.txt` (conditional `If-None-Match`)
//! - Official Warframe Wiki (`wiki.warframe.com/w/... ?action=raw` for Coda/Tenet/Nightwave/Baro)

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, ETAG, IF_NONE_MATCH};
use serde_json::Value;
use warmon_domain::{
    ArbiScheduleEntry, BaroVisit, BaroVisitItem, CatalogItem, CatalogRecipe, CatalogRelic,
    DropSource, GameDataLocale, InternalPath, MarketSlug, RecipeIngredient, RelicReward,
    SeedBundle, VendorWeaponOffering, WfmCatalogItem,
};

use crate::{Clock, NetworkError, SystemClock};

pub const WARMON_USER_AGENT: &str = "WarMon/0.1.0 (+https://github.com/warmon-app/warmon)";

#[derive(Debug, Clone)]
pub struct CatalogEndpoints {
    pub de_origin_base: String,
    pub de_content_base: String,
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
            de_content_base: "https://content.warframe.com/PublicExport".to_owned(),
            wfcd_drops_base: "https://drops.warframestat.us/data".to_owned(),
            wfcd_items_base: "https://cdn.jsdelivr.net/npm/@wfcd/items@latest".to_owned(),
            browse_wf_base: "https://browse.wf".to_owned(),
            wiki_base: "https://wiki.warframe.com".to_owned(),
            wfm_base: "https://api.warframe.market".to_owned(),
        }
    }
}

/// Structured outcome of a live catalog sync with per-dataset completeness flags so storage
/// never wipes previously valid cached tables after a partial upstream failure.
#[derive(Debug, Clone)]
pub struct LiveCatalogFetchOutcome {
    pub bundle: SeedBundle,
    /// True only when DE Public Export index and all core item manifests succeeded.
    pub items_complete: bool,
    /// True only when `ExportRecipes` succeeded.
    pub recipes_complete: bool,
    /// True only when WFCD `Relics.json` succeeded with non-empty relics.
    pub relics_complete: bool,
    /// Upstream source identifiers that failed or were missing from the index.
    pub failed_sources: Vec<String>,
}

impl LiveCatalogFetchOutcome {
    pub fn is_fully_complete(&self) -> bool {
        self.items_complete
            && self.recipes_complete
            && self.relics_complete
            && self.failed_sources.is_empty()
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
        let compressed = crate::read_response_bounded(resp, 4 * 1024 * 1024, "DE index").await?;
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

    /// Fetch and scrub a single DE Public Export JSON manifest from `content.warframe.com`.
    pub async fn fetch_de_manifest_json(&self, manifest_name: &str) -> Result<Value, NetworkError> {
        let url = format!(
            "{}/Manifest/{manifest_name}",
            self.endpoints.de_content_base.trim_end_matches('/')
        );
        let resp = self.http.get(&url).send().await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: format!("DE manifest fetch failed: {manifest_name}"),
            });
        }
        let text = crate::read_text_bounded(resp, 64 * 1024 * 1024, manifest_name).await?;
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
        let info_resp = self.http.get(&info_url).send().await?.error_for_status()?;
        let info: Value =
            crate::read_json_bounded(info_resp, 1024 * 1024, "WFCD drops info").await?;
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
        let all_resp = self.http.get(&all_url).send().await?.error_for_status()?;
        let all: Value =
            crate::read_json_bounded(all_resp, 64 * 1024 * 1024, "WFCD all drops").await?;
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
        let pkg_resp = self.http.get(&pkg_url).send().await?.error_for_status()?;
        let pkg: Value =
            crate::read_json_bounded(pkg_resp, 1024 * 1024, "WFCD package.json").await?;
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
        let relics_resp = self
            .http
            .get(&relics_url)
            .send()
            .await?
            .error_for_status()?;
        let text =
            crate::read_text_bounded(relics_resp, 64 * 1024 * 1024, "WFCD Relics.json").await?;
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
        let text = crate::read_text_bounded(resp, 4 * 1024 * 1024, "arbys.txt").await?;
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
        crate::read_text_bounded(resp, 16 * 1024 * 1024, page).await
    }

    /// Fetch `/v2/items` from `warframe.market` for tradability, slugs, ducats, and thumbnails.
    pub async fn fetch_wfm_v2_items(&self) -> Result<Vec<Value>, NetworkError> {
        let url = format!("{}/v2/items", self.endpoints.wfm_base.trim_end_matches('/'));
        let resp = self
            .http
            .get(&url)
            .header("Platform", "pc")
            .header("Language", "en")
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: "WFM /v2/items fetch failed".to_owned(),
            });
        }
        let doc: Value = crate::read_json_bounded(resp, 16 * 1024 * 1024, "WFM /v2/items").await?;
        Ok(doc
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// Fetch a complete live Warframe catalog bundle from DE Public Export, WFM `/v2/items`,
    /// WFCD `Relics.json`, and `browse.wf/arbys.txt`. Individual upstream failures degrade
    /// gracefully without discarding already-fetched data.
    pub async fn fetch_full_live_catalog(&self, locale: GameDataLocale) -> SeedBundle {
        self.fetch_full_live_catalog_checked(locale).await.bundle
    }

    /// Fetch live Warframe catalog datasets and report per-dataset completeness alongside any
    /// failed upstream sources so callers only perform full-table replacement when complete.
    pub async fn fetch_full_live_catalog_checked(
        &self,
        locale: GameDataLocale,
    ) -> LiveCatalogFetchOutcome {
        let mut items_map: BTreeMap<String, CatalogItem> = BTreeMap::new();
        let mut recipes: Vec<CatalogRecipe> = Vec::new();
        let mut textures: BTreeMap<String, String> = BTreeMap::new();
        let mut failed_sources: Vec<String> = Vec::new();
        let mut items_complete = false;
        let mut recipes_complete = false;

        // 1. Fetch DE Public Export index + manifests concurrently.
        match self.fetch_de_index(locale, None).await {
            Ok(Some((manifests, _))) => {
                let pick = |prefix: &str| -> Option<String> {
                    manifests.iter().find(|m| m.starts_with(prefix)).cloned()
                };

                let manifest_names = [
                    ("ExportManifest", pick("ExportManifest")),
                    ("ExportWarframes", pick("ExportWarframes")),
                    ("ExportWeapons", pick("ExportWeapons")),
                    ("ExportUpgrades", pick("ExportUpgrades")),
                    ("ExportResources", pick("ExportResources")),
                    ("ExportSentinels", pick("ExportSentinels")),
                    ("ExportGear", pick("ExportGear")),
                    ("ExportRelicArcane", pick("ExportRelicArcane")),
                    ("ExportCustoms", pick("ExportCustoms")),
                    ("ExportKeys", pick("ExportKeys")),
                    ("ExportDrones", pick("ExportDrones")),
                    ("ExportRecipes", pick("ExportRecipes")),
                ];

                let mut present_item_manifests = 0usize;
                let mut succeeded_item_manifests = 0usize;
                let mut missing_mandatory = false;
                for (kind, name) in &manifest_names {
                    if name.is_none() {
                        missing_mandatory = true;
                        failed_sources.push((*kind).to_owned());
                    } else if *kind != "ExportRecipes" {
                        present_item_manifests += 1;
                    }
                }

                let futs = manifest_names.into_iter().filter_map(|(kind, name)| {
                    name.map(|n| async move { (kind, self.fetch_de_manifest_json(&n).await) })
                });
                let results = futures_util::future::join_all(futs).await;

                // Parse ExportManifest first so texture paths are ready for every item.
                let mut manifest_textures_valid = false;
                for (kind, res) in &results {
                    if *kind == "ExportManifest"
                        && let Ok(doc) = res
                        && let Some(arr) = doc.get("Manifest").and_then(Value::as_array)
                    {
                        for entry in arr {
                            if let (Some(u), Some(tex)) = (
                                entry.get("uniqueName").and_then(Value::as_str),
                                entry.get("textureLocation").and_then(Value::as_str),
                            ) && let Ok(norm) = InternalPath::normalize(u)
                            {
                                textures.insert(norm.into_inner(), tex.to_owned());
                            }
                        }
                        manifest_textures_valid = !textures.is_empty();
                    }
                }

                // Parse all item manifests BEFORE `ExportRecipes` so blueprint synthesis can resolve
                // Gear, Companion, Cosmetic, Key, Drone, and Arcane/Relic result names & textures.
                let mut recipes_doc: Option<Value> = None;
                for (kind, res) in results {
                    let Ok(doc) = res else {
                        failed_sources.push(kind.to_owned());
                        continue;
                    };
                    if kind == "ExportManifest" {
                        if manifest_textures_valid {
                            succeeded_item_manifests += 1;
                        } else {
                            failed_sources.push("ExportManifest".to_owned());
                        }
                        continue;
                    }
                    if kind == "ExportRecipes" {
                        let valid_recipes = doc
                            .get("ExportRecipes")
                            .and_then(Value::as_array)
                            .is_some_and(|a| !a.is_empty());
                        if valid_recipes {
                            recipes_doc = Some(doc);
                        } else {
                            failed_sources.push("ExportRecipes".to_owned());
                        }
                        continue;
                    }
                    let default_cat = match kind {
                        "ExportWarframes" => Some("Warframe"),
                        "ExportWeapons" => Some("Weapon"),
                        "ExportUpgrades" => Some("Mod"),
                        "ExportResources" => Some("Resource"),
                        "ExportSentinels" => Some("Companion"),
                        "ExportGear" | "ExportDrones" => Some("Gear"),
                        "ExportRelicArcane" => Some("Relic"),
                        "ExportCustoms" => Some("Cosmetic"),
                        "ExportKeys" => Some("Key"),
                        _ => None,
                    };
                    let Some(cat) = default_cat else {
                        continue;
                    };
                    if doc.get(kind).and_then(Value::as_array).is_none() {
                        failed_sources.push(kind.to_owned());
                        continue;
                    }
                    let parsed_count =
                        parse_de_items_array(&doc, kind, cat, &textures, &mut items_map);
                    if parsed_count == 0 {
                        failed_sources.push(kind.to_owned());
                    } else {
                        succeeded_item_manifests += 1;
                    }
                }

                if let Some(doc) = recipes_doc {
                    parse_de_recipes_array(&doc, &textures, &mut recipes, &mut items_map);
                    recipes_complete = !recipes.is_empty();
                    if !recipes_complete {
                        failed_sources.push("ExportRecipes".to_owned());
                    }
                } else if !failed_sources.iter().any(|s| s == "ExportRecipes") {
                    failed_sources.push("ExportRecipes".to_owned());
                }

                // Register manifest-only pickup/key textures (e.g. Dojo pigment pickups, Dojo keys)
                // that appear in player inventory holdings without a dedicated item manifest entry.
                for (path, tex) in &textures {
                    let manifest_cat = if path.contains("/DojoColors/") {
                        Some("Resource")
                    } else if path.starts_with("/Lotus/Types/Keys/") {
                        Some("Key")
                    } else {
                        None
                    };
                    if let Some(cat) = manifest_cat
                        && !items_map.contains_key(path)
                        && let Ok(internal_path) = InternalPath::normalize(path)
                    {
                        items_map.insert(
                            path.clone(),
                            CatalogItem {
                                internal_path,
                                category: cat.to_owned(),
                                name_en: humanize_path_tail(path),
                                localized_names: BTreeMap::new(),
                                mastery_req: None,
                                tradable: false,
                                vaulted: false,
                                ducats: None,
                                max_rank: None,
                                texture_path: Some(tex.clone()),
                                extra: Value::Null,
                            },
                        );
                    }
                }

                items_complete = !missing_mandatory
                    && manifest_textures_valid
                    && present_item_manifests > 0
                    && succeeded_item_manifests == present_item_manifests
                    && recipes_complete
                    && !items_map.is_empty();
            }
            Ok(None) | Err(_) => {
                failed_sources.push("DEIndex".to_owned());
            }
        }

        // 2. Fetch WFM /v2/items, WFCD Relics.json, and browse.wf/arbys.txt concurrently.
        let (wfm_res, relics_res, arbi_res) = tokio::join!(
            self.fetch_wfm_v2_items(),
            self.fetch_wfcd_relics_if_changed(None),
            self.fetch_arbi_schedule(None),
        );

        let mut wfm_items = Vec::new();
        match wfm_res {
            Ok(raw_wfm) if !raw_wfm.is_empty() => {
                let accepted = merge_wfm_v2_items(&raw_wfm, &mut items_map, &mut wfm_items);
                if accepted == 0 {
                    items_complete = false;
                    failed_sources.push("WfmItems".to_owned());
                }
            }
            _ => {
                items_complete = false;
                failed_sources.push("WfmItems".to_owned());
            }
        }

        let (catalog_relics, relics_complete) = match relics_res {
            Ok(Some((relics, _))) if !relics.is_empty() => (relics, true),
            _ => {
                // WFCD relics contribute supplemental `CatalogItem` entries and vaulted flags.
                items_complete = false;
                failed_sources.push("WfcdRelics".to_owned());
                (Vec::new(), false)
            }
        };

        // Ensure relic catalog items carry readable names & vaulted flags.
        for relic in &catalog_relics {
            let key = relic.relic_path.as_str().to_owned();
            let entry = items_map.entry(key).or_insert_with(|| CatalogItem {
                internal_path: relic.relic_path.clone(),
                category: "Relic".to_owned(),
                name_en: relic.name_en.clone(),
                localized_names: BTreeMap::new(),
                mastery_req: None,
                tradable: true,
                vaulted: relic.vaulted,
                ducats: None,
                max_rank: None,
                texture_path: textures.get(relic.relic_path.as_str()).cloned(),
                extra: Value::Null,
            });
            entry.vaulted = relic.vaulted;
            entry.tradable = true;
            if entry.name_en.is_empty() {
                entry.name_en.clone_from(&relic.name_en);
            }
        }

        let arbi_schedule = if let Ok(Some((s, _))) = arbi_res {
            s
        } else {
            failed_sources.push("ArbiSchedule".to_owned());
            Vec::new()
        };

        LiveCatalogFetchOutcome {
            bundle: SeedBundle {
                schema_version: 1,
                kind: "live".to_owned(),
                catalog_items: items_map.into_values().collect(),
                catalog_recipes: recipes,
                catalog_relics,
                arbi_schedule,
                wfm_items,
                ..Default::default()
            },
            items_complete,
            recipes_complete,
            relics_complete,
            failed_sources,
        }
    }
}

fn parse_de_items_array(
    doc: &Value,
    root_key: &str,
    default_category: &str,
    textures: &BTreeMap<String, String>,
    items_map: &mut BTreeMap<String, CatalogItem>,
) -> usize {
    let Some(arr) = doc.get(root_key).and_then(Value::as_array) else {
        return 0;
    };
    let mut accepted = 0usize;
    for entry in arr {
        let Some(raw_unique) = entry.get("uniqueName").and_then(Value::as_str) else {
            continue;
        };
        let Ok(internal_path) = InternalPath::normalize(raw_unique) else {
            continue;
        };
        let Some(name_en) = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        // Strip DE `<ARCHWING>` prefix cleanly for readable display names.
        let clean_name = name_en
            .strip_prefix("<ARCHWING> ")
            .unwrap_or(name_en)
            .to_owned();

        let category = match default_category {
            "Weapon" => match entry.get("productCategory").and_then(Value::as_str) {
                Some("LongGuns") => "Primary",
                Some("Pistols") => "Secondary",
                Some("Melee") => "Melee",
                Some("SpaceGuns") => "Archgun",
                Some("SpaceMelee") => "Archmelee",
                _ => "Weapon",
            },
            "Relic" => {
                if internal_path.as_str().contains("/CosmeticEnhancers/")
                    || entry.get("rarity").is_some()
                {
                    "Arcane"
                } else {
                    "Relic"
                }
            }
            "Resource" => {
                if internal_path.as_str().contains("/Prime") || clean_name.contains(" Prime ") {
                    "PrimePart"
                } else {
                    "Resource"
                }
            }
            other => other,
        };

        let mastery_req = entry
            .get("masteryReq")
            .and_then(Value::as_i64)
            .map(|v| v as i32);
        let max_rank = entry
            .get("fusionLimit")
            .or_else(|| entry.get("maxLevelCap"))
            .and_then(Value::as_i64)
            .map(|v| v as i32);
        let texture_path = textures.get(internal_path.as_str()).cloned();
        let mut extra = serde_json::Map::new();
        if let Some(desc) = entry.get("description").and_then(Value::as_str)
            && !desc.is_empty()
        {
            extra.insert("description".to_owned(), Value::String(desc.to_owned()));
        }
        if let Some(rarity) = entry.get("rarity").and_then(Value::as_str) {
            extra.insert("rarity".to_owned(), Value::String(rarity.to_owned()));
        }

        let key = internal_path.as_str().to_owned();
        items_map.insert(
            key,
            CatalogItem {
                internal_path,
                category: category.to_owned(),
                name_en: clean_name,
                localized_names: BTreeMap::new(),
                mastery_req,
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank,
                texture_path,
                extra: if extra.is_empty() {
                    Value::Null
                } else {
                    Value::Object(extra)
                },
            },
        );
        accepted += 1;
    }
    accepted
}

fn parse_de_recipes_array(
    doc: &Value,
    textures: &BTreeMap<String, String>,
    recipes: &mut Vec<CatalogRecipe>,
    items_map: &mut BTreeMap<String, CatalogItem>,
) {
    let Some(arr) = doc.get("ExportRecipes").and_then(Value::as_array) else {
        return;
    };
    for entry in arr {
        let (Some(raw_recipe), Some(raw_result)) = (
            entry.get("uniqueName").and_then(Value::as_str),
            entry.get("resultType").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (Ok(recipe_path), Ok(result_path)) = (
            InternalPath::normalize(raw_recipe),
            InternalPath::normalize(raw_result),
        ) else {
            continue;
        };
        let ingredients = entry
            .get("ingredients")
            .and_then(Value::as_array)
            .map_or_default(|ings| {
                ings.iter()
                    .filter_map(|ing| {
                        let p = ing.get("ItemType").and_then(Value::as_str)?;
                        let count = ing.get("ItemCount").and_then(Value::as_i64).unwrap_or(1);
                        let norm = InternalPath::normalize(p).ok()?;
                        Some(RecipeIngredient {
                            ingredient_path: norm,
                            count,
                        })
                    })
                    .collect()
            });
        let result_count = entry.get("num").and_then(Value::as_i64).unwrap_or(1);
        let build_time_sec = entry.get("buildTime").and_then(Value::as_i64);
        let build_price = entry.get("buildPrice").and_then(Value::as_i64);

        // Register a readable `<Result Name> Blueprint` entry for the recipe path itself so
        // Blueprint holdings resolve cleanly in Inventory & Foundry (and always pick up a direct
        // `ExportManifest` recipe texture even if the result item has no catalog entry).
        let result_name = items_map
            .get(result_path.as_str())
            .map(|it| it.name_en.clone());
        let result_tex = textures.get(recipe_path.as_str()).cloned().or_else(|| {
            items_map
                .get(result_path.as_str())
                .and_then(|it| it.texture_path.clone())
        });
        if result_name.is_some() || result_tex.is_some() {
            let bp_name = match result_name {
                Some(rname) if rname.ends_with("Blueprint") => rname,
                Some(rname) => format!("{rname} Blueprint"),
                None => humanize_path_tail(recipe_path.as_str()),
            };
            let bp_cat = if bp_name.contains("Prime") {
                "PrimePart"
            } else {
                "Blueprint"
            };
            let entry = items_map
                .entry(recipe_path.as_str().to_owned())
                .or_insert_with(|| CatalogItem {
                    internal_path: recipe_path.clone(),
                    category: bp_cat.to_owned(),
                    name_en: bp_name,
                    localized_names: BTreeMap::new(),
                    mastery_req: None,
                    tradable: false,
                    vaulted: false,
                    ducats: None,
                    max_rank: None,
                    texture_path: result_tex.clone(),
                    extra: Value::Null,
                });
            if entry.texture_path.is_none() && result_tex.is_some() {
                entry.texture_path = result_tex;
            }
        }

        recipes.push(CatalogRecipe {
            recipe_path,
            result_path,
            result_count,
            build_time_sec,
            build_price,
            ingredients,
            extra: Value::Null,
        });
    }
}

fn merge_wfm_v2_items(
    raw_wfm: &[Value],
    items_map: &mut BTreeMap<String, CatalogItem>,
    wfm_items: &mut Vec<WfmCatalogItem>,
) -> usize {
    let before = wfm_items.len();
    for it in raw_wfm {
        let Some(slug_raw) = it.get("slug").and_then(Value::as_str) else {
            continue;
        };
        let Ok(slug) = MarketSlug::new(slug_raw) else {
            continue;
        };
        let item_id = it
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(slug_raw)
            .to_owned();
        let game_ref = it
            .get("gameRef")
            .and_then(Value::as_str)
            .and_then(|s| InternalPath::normalize(s).ok());
        let name_en = it
            .pointer("/i18n/en/name")
            .and_then(Value::as_str)
            .unwrap_or(slug_raw)
            .to_owned();
        let thumb = it
            .pointer("/i18n/en/thumb")
            .or_else(|| it.pointer("/i18n/en/icon"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let ducats = it.get("ducats").and_then(Value::as_i64).map(|d| d as i32);
        let max_rank = it.get("maxRank").and_then(Value::as_i64).map(|r| r as i32);
        let vaulted = it.get("vaulted").and_then(Value::as_bool).unwrap_or(false);
        let trading_tax = it.get("tradingTax").and_then(Value::as_i64);
        let tags: Vec<String> = it
            .get("tags")
            .and_then(Value::as_array)
            .map_or_default(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            });
        let subtypes: Vec<String> =
            it.get("subtypes")
                .and_then(Value::as_array)
                .map_or_default(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                });
        let set_root = it.get("setRoot").and_then(Value::as_bool).unwrap_or(false)
            || tags.iter().any(|t| t == "set");

        if let Some(ref path) = game_ref {
            let key = path.as_str().to_owned();
            let item = items_map.entry(key).or_insert_with(|| CatalogItem {
                internal_path: path.clone(),
                category: infer_wfm_category(&tags),
                name_en: name_en.clone(),
                localized_names: BTreeMap::new(),
                mastery_req: None,
                tradable: true,
                vaulted,
                ducats,
                max_rank,
                texture_path: None,
                extra: Value::Null,
            });
            item.tradable = true;
            if ducats.is_some() {
                item.ducats = ducats;
            }
            if vaulted {
                item.vaulted = true;
            }
            if item.max_rank.is_none() {
                item.max_rank = max_rank;
            }
            if item.name_en.is_empty() {
                item.name_en = name_en;
            }
            let obj = match &mut item.extra {
                Value::Object(m) => m,
                other => {
                    *other = Value::Object(serde_json::Map::new());
                    match other {
                        Value::Object(m) => m,
                        _ => unreachable!(),
                    }
                }
            };
            obj.insert("wfm_slug".to_owned(), Value::String(slug_raw.to_owned()));
            if let Some(th) = thumb {
                obj.insert("wfm_thumb".to_owned(), Value::String(th));
            }
        }

        wfm_items.push(WfmCatalogItem {
            item_id,
            slug,
            internal_path: game_ref,
            tags,
            ducats,
            trading_tax,
            tradable: true,
            set_root,
            max_rank,
            subtypes,
        });
    }
    wfm_items.len().saturating_sub(before)
}

fn infer_wfm_category(tags: &[String]) -> String {
    if tags.iter().any(|t| t == "arcane_enhancement") {
        "Arcane".to_owned()
    } else if tags.iter().any(|t| t == "mod") {
        "Mod".to_owned()
    } else if tags.iter().any(|t| t == "relic") {
        "Relic".to_owned()
    } else if tags.iter().any(|t| t == "prime") {
        "PrimePart".to_owned()
    } else if tags.iter().any(|t| t == "warframe") {
        "Warframe".to_owned()
    } else if tags.iter().any(|t| t == "weapon") {
        "Weapon".to_owned()
    } else {
        "Market".to_owned()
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

fn humanize_path_tail(internal_path: &str) -> String {
    let tail = internal_path.rsplit('/').next().unwrap_or(internal_path);
    let mut out = String::with_capacity(tail.len() + 8);
    let mut prev_lower = false;
    let mut prev_alpha = false;
    for ch in tail.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            prev_lower = false;
            prev_alpha = false;
            continue;
        }
        if ((ch.is_ascii_uppercase() && prev_lower) || (ch.is_ascii_digit() && prev_alpha))
            && !out.is_empty()
            && !out.ends_with(' ')
        {
            out.push(' ');
        }
        out.push(ch);
        prev_lower = ch.is_ascii_lowercase();
        prev_alpha = ch.is_ascii_alphabetic();
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn recipes_synthesize_gear_and_manifest_only_blueprints() {
        let mut textures = BTreeMap::new();
        textures.insert(
            "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall".to_owned(),
            "/Lotus/Interface/Icons/StoreIcons/Gear/Spawners/BallSpawnerInfestedBait.png!00_abc"
                .to_owned(),
        );
        textures.insert(
            "/Lotus/Types/Recipes/Components/VorBoltRemoverBlueprint".to_owned(),
            "/Lotus/Interface/Icons/StoreIcons/MiscItems/GrineerShackleRelease.png!00_def"
                .to_owned(),
        );

        let gear_doc = serde_json::json!({
            "ExportGear": [
                {
                    "uniqueName": "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
                    "name": "Pherliac Pods"
                }
            ]
        });
        let recipes_doc = serde_json::json!({
            "ExportRecipes": [
                {
                    "uniqueName": "/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint",
                    "resultType": "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
                    "ingredients": []
                },
                {
                    "uniqueName": "/Lotus/Types/Recipes/Components/VorBoltRemoverBlueprint",
                    "resultType": "/Lotus/Types/Recipes/Components/VorBoltRemoverFakeItem",
                    "ingredients": []
                }
            ]
        });

        let mut items_map = BTreeMap::new();
        let mut recipes = Vec::new();
        parse_de_items_array(&gear_doc, "ExportGear", "Gear", &textures, &mut items_map);
        parse_de_recipes_array(&recipes_doc, &textures, &mut recipes, &mut items_map);

        let bait_bp = items_map
            .get("/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint")
            .expect("gear blueprint must be synthesized");
        assert_eq!(bait_bp.name_en, "Pherliac Pods Blueprint");
        assert_eq!(
            bait_bp.texture_path.as_deref(),
            Some(
                "/Lotus/Interface/Icons/StoreIcons/Gear/Spawners/BallSpawnerInfestedBait.png!00_abc"
            )
        );

        let vor_bp = items_map
            .get("/Lotus/Types/Recipes/Components/VorBoltRemoverBlueprint")
            .expect("manifest-textured blueprint must be synthesized even without result item");
        assert_eq!(vor_bp.name_en, "Vor Bolt Remover Blueprint");
        assert_eq!(
            vor_bp.texture_path.as_deref(),
            Some("/Lotus/Interface/Icons/StoreIcons/MiscItems/GrineerShackleRelease.png!00_def")
        );
    }

    #[test]
    fn full_live_catalog_resolves_recipes_regardless_of_manifest_order() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");

        rt.block_on(async {
            // Adversarially list `ExportRecipes` FIRST and `ExportManifest` LAST.
            let index_plain = [
                "ExportRecipes_en.json!00_rec",
                "ExportGear_en.json!00_gear",
                "ExportSentinels_en.json!00_sent",
                "ExportCustoms_en.json!00_cust",
                "ExportKeys_en.json!00_keys",
                "ExportDrones_en.json!00_drn",
                "ExportManifest.json!00_man",
            ]
            .join("\n");
            let mut index_lzma = Vec::new();
            lzma_rs::lzma_compress(&mut Cursor::new(index_plain.as_bytes()), &mut index_lzma)
                .expect("lzma compress");

            let routes: HashMap<&'static str, Vec<u8>> = HashMap::from([
                ("/index_en.txt.lzma", index_lzma),
                (
                    "/Manifest/ExportManifest.json!00_man",
                    serde_json::json!({
                        "Manifest": [
                            {
                                "uniqueName": "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
                                "textureLocation": "/Lotus/Interface/Icons/BallSpawnerInfestedBait.png!00_a"
                            },
                            {
                                "uniqueName": "/Lotus/Types/Sentinels/SentinelPowersuits/RadarPowerSuit",
                                "textureLocation": "/Lotus/Interface/Icons/Oxylus.png!00_b"
                            },
                            {
                                "uniqueName": "/Lotus/Upgrades/Skins/Effects/FootstepsPetals",
                                "textureLocation": "/Lotus/Interface/Icons/PetalEphemera.png!00_c"
                            },
                            {
                                "uniqueName": "/Lotus/Types/Keys/InfestedAladVQuest/AssassinateInfestedAladVKey",
                                "textureLocation": "/Lotus/Interface/Quests/AladKey.png!00_d"
                            },
                            {
                                "uniqueName": "/Lotus/Types/Items/Research/DojoColors/GenericDojoColorPigment",
                                "textureLocation": "/Lotus/Interface/Icons/PigmentPickup.png!00_e"
                            }
                        ]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportGear_en.json!00_gear",
                    serde_json::json!({
                        "ExportGear": [{
                            "uniqueName": "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
                            "name": "Pherliac Pods"
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportSentinels_en.json!00_sent",
                    serde_json::json!({
                        "ExportSentinels": [{
                            "uniqueName": "/Lotus/Types/Sentinels/SentinelPowersuits/RadarPowerSuit",
                            "name": "Oxylus"
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportCustoms_en.json!00_cust",
                    serde_json::json!({
                        "ExportCustoms": [{
                            "uniqueName": "/Lotus/Upgrades/Skins/Effects/FootstepsPetals",
                            "name": "Spring Step Ephemera"
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportKeys_en.json!00_keys",
                    serde_json::json!({
                        "ExportKeys": [{
                            "uniqueName": "/Lotus/Types/Keys/InfestedAladVQuest/AssassinateInfestedAladVKey",
                            "name": "Mutalist Alad V Assassinate"
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportDrones_en.json!00_drn",
                    serde_json::json!({
                        "ExportDrones": [{
                            "uniqueName": "/Lotus/Types/Ship/AdvancedResourceDrone",
                            "name": "Titan Extractor Prime"
                        }]
                    })
                    .to_string()
                    .into_bytes(),
                ),
                (
                    "/Manifest/ExportRecipes_en.json!00_rec",
                    serde_json::json!({
                        "ExportRecipes": [
                            {
                                "uniqueName": "/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint",
                                "resultType": "/Lotus/Types/Restoratives/Consumable/InfestedBaitBall",
                                "ingredients": []
                            },
                            {
                                "uniqueName": "/Lotus/Types/Recipes/SentinelRecipes/RadarSentinelBlueprint",
                                "resultType": "/Lotus/Types/Sentinels/SentinelPowersuits/RadarPowerSuit",
                                "ingredients": []
                            },
                            {
                                "uniqueName": "/Lotus/Types/Recipes/WarframeSkins/FootstepsPetalsBlueprint",
                                "resultType": "/Lotus/Upgrades/Skins/Effects/FootstepsPetals",
                                "ingredients": []
                            },
                            {
                                "uniqueName": "/Lotus/Types/Keys/InfestedAladVQuest/InfestedAladKeyBlueprint",
                                "resultType": "/Lotus/Types/Keys/InfestedAladVQuest/AssassinateInfestedAladVKey",
                                "ingredients": []
                            }
                        ]
                    })
                    .to_string()
                    .into_bytes(),
                ),
            ]);

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind loopback");
            let addr = listener.local_addr().expect("addr");
            let routes = Arc::new(routes);
            let server = tokio::spawn({
                let routes = Arc::clone(&routes);
                async move {
                    while let Ok((mut stream, _)) = listener.accept().await {
                        let routes = Arc::clone(&routes);
                        tokio::spawn(async move {
                            let mut buf = [0u8; 4096];
                            let Ok(n) = stream.read(&mut buf).await else {
                                return;
                            };
                            let req_str = String::from_utf8_lossy(&buf[..n]);
                            let path = req_str
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let (status, body) = match routes.get(path) {
                                Some(b) => ("200 OK", b.as_slice()),
                                None => ("404 Not Found", b"{}".as_slice()),
                            };
                            let header = format!(
                                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                        });
                    }
                }
            });

            let base = format!("http://{addr}");
            let client = CatalogSyncClient::new(
                CatalogEndpoints {
                    de_origin_base: base.clone(),
                    de_content_base: base.clone(),
                    wfcd_drops_base: base.clone(),
                    wfcd_items_base: base.clone(),
                    browse_wf_base: base.clone(),
                    wiki_base: base.clone(),
                    wfm_base: base,
                },
                Arc::new(SystemClock),
            )
            .expect("client");

            let bundle = client.fetch_full_live_catalog(GameDataLocale::En).await;
            let by_path: HashMap<&str, &CatalogItem> = bundle
                .catalog_items
                .iter()
                .map(|i| (i.internal_path.as_str(), i))
                .collect();

            let bait = by_path
                .get("/Lotus/Types/Recipes/Components/InfestedBaitBallBlueprint")
                .expect("gear blueprint");
            assert_eq!(bait.name_en, "Pherliac Pods Blueprint");
            assert!(bait.texture_path.is_some());

            let oxylus = by_path
                .get("/Lotus/Types/Recipes/SentinelRecipes/RadarSentinelBlueprint")
                .expect("sentinel blueprint");
            assert_eq!(oxylus.name_en, "Oxylus Blueprint");
            assert!(oxylus.texture_path.is_some());

            let ephem = by_path
                .get("/Lotus/Types/Recipes/WarframeSkins/FootstepsPetalsBlueprint")
                .expect("customs blueprint");
            assert_eq!(ephem.name_en, "Spring Step Ephemera Blueprint");
            assert!(ephem.texture_path.is_some());

            let key = by_path
                .get("/Lotus/Types/Keys/InfestedAladVQuest/InfestedAladKeyBlueprint")
                .expect("key blueprint");
            assert_eq!(key.name_en, "Mutalist Alad V Assassinate Blueprint");
            assert!(key.texture_path.is_some());

            let pigment = by_path
                .get("/Lotus/Types/Items/Research/DojoColors/GenericDojoColorPigment")
                .expect("manifest-only dojo pigment");
            assert!(pigment.texture_path.is_some());

            server.abort();
        });
    }

    #[test]
    fn partial_manifest_failure_marks_items_incomplete() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        rt.block_on(async {
            let index_plain = "ExportManifest.json!00\r\nExportWarframes_en.json!00\r\nExportWeapons_en.json!00\r\nExportUpgrades_en.json!00\r\nExportResources_en.json!00\r\nExportRecipes_en.json!00\r\n";
            let mut index_body = Vec::new();
            lzma_rs::lzma_compress(&mut Cursor::new(index_plain.as_bytes()), &mut index_body)
                .expect("lzma compress");
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");

            let server = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let idx = index_body.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        if path.contains("ExportWeapons") {
                            let _ = stream
                                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                            return;
                        }
                        let body: Vec<u8> = if path.contains("index_en.txt.lzma") {
                            idx
                        } else if path.contains("ExportManifest") {
                            br#"{"Manifest":[]}"#.to_vec()
                        } else if path.contains("ExportWarframes") {
                            br#"{"ExportWarframes":[{"uniqueName":"/Lotus/Powersuits/Excalibur","name":"Excalibur"}]}"#.to_vec()
                        } else if path.contains("ExportUpgrades") {
                            br#"{"ExportUpgrades":[]}"#.to_vec()
                        } else if path.contains("ExportResources") {
                            br#"{"ExportResources":[]}"#.to_vec()
                        } else if path.contains("ExportRecipes") {
                            br#"{"ExportRecipes":[]}"#.to_vec()
                        } else if path.contains("/v2/items") {
                            br#"{"data":[]}"#.to_vec()
                        } else if path.contains("Relics.json") {
                            b"[]".to_vec()
                        } else {
                            Vec::new()
                        };
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            });

            let base = format!("http://{addr}");
            let client = CatalogSyncClient::new(
                CatalogEndpoints {
                    de_origin_base: base.clone(),
                    de_content_base: base.clone(),
                    wfcd_drops_base: base.clone(),
                    wfcd_items_base: base.clone(),
                    browse_wf_base: base.clone(),
                    wiki_base: base.clone(),
                    wfm_base: base,
                },
                Arc::new(SystemClock),
            )
            .expect("client");

            let outcome = client
                .fetch_full_live_catalog_checked(GameDataLocale::En)
                .await;
            assert!(!outcome.items_complete);
            assert!(!outcome.is_fully_complete());
            assert!(outcome.failed_sources.iter().any(|s| s == "ExportWeapons"));

            server.abort();
        });
    }

    #[test]
    fn http_200_empty_or_malformed_manifest_is_not_treated_as_complete() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");

        rt.block_on(async {
            let index_plain = "ExportManifest.json!00\r\nExportWarframes_en.json!00\r\nExportWeapons_en.json!00\r\nExportUpgrades_en.json!00\r\nExportResources_en.json!00\r\nExportRecipes_en.json!00\r\n";
            let mut index_body = Vec::new();
            lzma_rs::lzma_compress(&mut Cursor::new(index_plain.as_bytes()), &mut index_body)
                .expect("lzma compress");
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");

            let server = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let idx = index_body.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        // HTTP 200 `{}` malformed weapons & empty recipes must be rejected as incomplete!
                        let body: Vec<u8> = if path.contains("index_en.txt.lzma") {
                            idx
                        } else if path.contains("ExportManifest") {
                            br#"{"Manifest":[{"uniqueName":"/Lotus/Powersuits/Excalibur","textureLocation":"/Lotus/Interface/Icons/Excal.png"}]}"#.to_vec()
                        } else if path.contains("ExportWarframes") {
                            br#"{"ExportWarframes":[{"uniqueName":"/Lotus/Powersuits/Excalibur","name":"Excalibur"}]}"#.to_vec()
                        } else if path.contains("ExportWeapons") {
                            b"{}".to_vec()
                        } else if path.contains("ExportUpgrades") {
                            br#"{"ExportUpgrades":[{"uniqueName":"/Lotus/Upgrades/Mods/Rifle/Serration","name":"Serration"}]}"#.to_vec()
                        } else if path.contains("ExportResources") {
                            br#"{"ExportResources":[{"uniqueName":"/Lotus/Types/Items/MiscItems/AlloyPlate","name":"Alloy Plate"}]}"#.to_vec()
                        } else if path.contains("ExportRecipes") {
                            br#"{"ExportRecipes":[]}"#.to_vec()
                        } else if path.contains("/v2/items") {
                            br#"{"data":[{"id":"1","slug":"serration","gameRef":"/Lotus/Upgrades/Mods/Rifle/Serration","tags":["mod"]}]}"#.to_vec()
                        } else if path.contains("Relics.json") {
                            b"[]".to_vec()
                        } else {
                            Vec::new()
                        };
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            });

            let base = format!("http://{addr}");
            let client = CatalogSyncClient::new(
                CatalogEndpoints {
                    de_origin_base: base.clone(),
                    de_content_base: base.clone(),
                    wfcd_drops_base: base.clone(),
                    wfcd_items_base: base.clone(),
                    browse_wf_base: base.clone(),
                    wiki_base: base.clone(),
                    wfm_base: base,
                },
                Arc::new(SystemClock),
            )
            .expect("client");

            let outcome = client
                .fetch_full_live_catalog_checked(GameDataLocale::En)
                .await;
            assert!(!outcome.items_complete);
            assert!(!outcome.recipes_complete);
            assert!(outcome.failed_sources.iter().any(|s| s == "ExportWeapons"));
            assert!(outcome.failed_sources.iter().any(|s| s == "ExportRecipes"));

            server.abort();
        });
    }

    #[test]
    fn nonempty_arrays_of_malformed_records_and_wfcd_failure_prevent_full_replacement() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let rt = tokio::runtime::Runtime::new().expect("rt");
        rt.block_on(async {
            let index_plain = "ExportManifest.json!00\r\nExportWarframes_en.json!00\r\nExportWeapons_en.json!00\r\nExportUpgrades_en.json!00\r\nExportResources_en.json!00\r\nExportRecipes_en.json!00\r\n";
            let mut index_body = Vec::new();
            lzma_rs::lzma_compress(&mut Cursor::new(index_plain.as_bytes()), &mut index_body)
                .expect("lzma compress");
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let addr = listener.local_addr().expect("addr");

            let server = tokio::spawn(async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        break;
                    };
                    let idx = index_body.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 4096];
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        // Non-empty arrays containing only invalid `{}` objects MUST NOT pass!
                        let body: Vec<u8> = if path.contains("index_en.txt.lzma") {
                            idx
                        } else if path.contains("ExportManifest") {
                            br#"{"Manifest":[{}]}"#.to_vec()
                        } else if path.contains("ExportWarframes") {
                            br#"{"ExportWarframes":[{"uniqueName":"/Lotus/Powersuits/Excalibur","name":"Excalibur"}]}"#.to_vec()
                        } else if path.contains("ExportWeapons") {
                            br#"{"ExportWeapons":[{}]}"#.to_vec()
                        } else if path.contains("ExportUpgrades") {
                            br#"{"ExportUpgrades":[{"uniqueName":"/Lotus/Upgrades/Mods/Rifle/Serration","name":"Serration"}]}"#.to_vec()
                        } else if path.contains("ExportResources") {
                            br#"{"ExportResources":[{"uniqueName":"/Lotus/Types/Items/MiscItems/AlloyPlate","name":"Alloy Plate"}]}"#.to_vec()
                        } else if path.contains("ExportRecipes") {
                            br#"{"ExportRecipes":[{"uniqueName":"/Lotus/Recipes/ExcalBp","resultType":"/Lotus/Powersuits/Excalibur","ingredients":[]}]}"#.to_vec()
                        } else if path.contains("/v2/items") {
                            br#"{"data":[{}]}"#.to_vec()
                        } else if path.contains("Relics.json") {
                            b"[]".to_vec()
                        } else {
                            Vec::new()
                        };
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            });

            let base = format!("http://{addr}");
            let client = CatalogSyncClient::new(
                CatalogEndpoints {
                    de_origin_base: base.clone(),
                    de_content_base: base.clone(),
                    wfcd_drops_base: base.clone(),
                    wfcd_items_base: base.clone(),
                    browse_wf_base: base.clone(),
                    wiki_base: base.clone(),
                    wfm_base: base,
                },
                Arc::new(SystemClock),
            )
            .expect("client");

            let outcome = client
                .fetch_full_live_catalog_checked(GameDataLocale::En)
                .await;
            assert!(!outcome.items_complete);
            assert!(outcome.failed_sources.iter().any(|s| s == "ExportManifest"));
            assert!(outcome.failed_sources.iter().any(|s| s == "ExportWeapons"));
            assert!(outcome.failed_sources.iter().any(|s| s == "WfmItems"));
            assert!(outcome.failed_sources.iter().any(|s| s == "WfcdRelics"));

            server.abort();
        });
    }

    #[test]
    fn missing_sentinels_manifest_from_index_blocks_full_item_replacement() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let rt = tokio::runtime::Runtime::new().expect("rt");
        rt.block_on(async {
            let run_case = |include_sentinels: bool| async move {
                let mut index_plain = "ExportManifest.json!00\r\nExportWarframes_en.json!00\r\nExportWeapons_en.json!00\r\nExportUpgrades_en.json!00\r\nExportResources_en.json!00\r\nExportGear_en.json!00\r\nExportRelicArcane_en.json!00\r\nExportCustoms_en.json!00\r\nExportKeys_en.json!00\r\nExportDrones_en.json!00\r\nExportRecipes_en.json!00\r\n".to_owned();
                if include_sentinels {
                    index_plain.push_str("ExportSentinels_en.json!00\r\n");
                }
                let mut index_body = Vec::new();
                lzma_rs::lzma_compress(&mut Cursor::new(index_plain.as_bytes()), &mut index_body)
                    .expect("lzma compress");
                let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
                let addr = listener.local_addr().expect("addr");

                let server = tokio::spawn(async move {
                    loop {
                        let Ok((mut stream, _)) = listener.accept().await else {
                            break;
                        };
                        let idx = index_body.clone();
                        tokio::spawn(async move {
                            let mut buf = vec![0u8; 4096];
                            let Ok(n) = stream.read(&mut buf).await else {
                                return;
                            };
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let path = req
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let body: Vec<u8> = if path.contains("index_en.txt.lzma") {
                                idx
                            } else if path.contains("ExportManifest") {
                                br#"{"Manifest":[{"uniqueName":"/Lotus/Powersuits/Excalibur","textureLocation":"/Lotus/Interface/Icons/Excal.png"}]}"#.to_vec()
                            } else if path.contains("ExportWarframes") {
                                br#"{"ExportWarframes":[{"uniqueName":"/Lotus/Powersuits/Excalibur","name":"Excalibur"}]}"#.to_vec()
                            } else if path.contains("ExportWeapons") {
                                br#"{"ExportWeapons":[{"uniqueName":"/Lotus/Weapons/Braton","name":"Braton"}]}"#.to_vec()
                            } else if path.contains("ExportUpgrades") {
                                br#"{"ExportUpgrades":[{"uniqueName":"/Lotus/Upgrades/Mods/Rifle/Serration","name":"Serration"}]}"#.to_vec()
                            } else if path.contains("ExportResources") {
                                br#"{"ExportResources":[{"uniqueName":"/Lotus/Types/Items/MiscItems/AlloyPlate","name":"Alloy Plate"}]}"#.to_vec()
                            } else if path.contains("ExportSentinels") {
                                br#"{"ExportSentinels":[{"uniqueName":"/Lotus/Types/Sentinels/CarrierPrime","name":"Carrier Prime"}]}"#.to_vec()
                            } else if path.contains("ExportGear") {
                                br#"{"ExportGear":[{"uniqueName":"/Lotus/Types/Restoratives/Cipher","name":"Cipher"}]}"#.to_vec()
                            } else if path.contains("ExportRelicArcane") {
                                br#"{"ExportRelicArcane":[{"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionABronze","name":"Lith A1 Relic"}]}"#.to_vec()
                            } else if path.contains("ExportCustoms") {
                                br#"{"ExportCustoms":[{"uniqueName":"/Lotus/Upgrades/Skins/Cape","name":"Syandana"}]}"#.to_vec()
                            } else if path.contains("ExportKeys") {
                                br#"{"ExportKeys":[{"uniqueName":"/Lotus/Types/Keys/DojoKey","name":"Clan Key"}]}"#.to_vec()
                            } else if path.contains("ExportDrones") {
                                br#"{"ExportDrones":[{"uniqueName":"/Lotus/Types/Drones/Titan","name":"Titan Extractor"}]}"#.to_vec()
                            } else if path.contains("ExportRecipes") {
                                br#"{"ExportRecipes":[{"uniqueName":"/Lotus/Recipes/ExcalBp","resultType":"/Lotus/Powersuits/Excalibur","ingredients":[]}]}"#.to_vec()
                            } else if path.contains("/v2/items") {
                                br#"{"data":[{"id":"1","slug":"serration","gameRef":"/Lotus/Upgrades/Mods/Rifle/Serration","tags":["mod"]}]}"#.to_vec()
                            } else if path.contains("package.json") {
                                br#"{"version":"1.2.3"}"#.to_vec()
                            } else if path.contains("Relics.json") {
                                br#"[{"uniqueName":"/Lotus/Types/Game/Projections/T1VoidProjectionABronze","name":"Lith A1 Intact","drops":[]}]"#.to_vec()
                            } else if path.contains("arbys.txt") {
                                b"1700000000,SolNode1\n".to_vec()
                            } else {
                                Vec::new()
                            };
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes()).await;
                            let _ = stream.write_all(&body).await;
                        });
                    }
                });

                let base = format!("http://{addr}");
                let client = CatalogSyncClient::new(
                    CatalogEndpoints {
                        de_origin_base: base.clone(),
                        de_content_base: base.clone(),
                        wfcd_drops_base: base.clone(),
                        wfcd_items_base: base.clone(),
                        browse_wf_base: base.clone(),
                        wiki_base: base.clone(),
                        wfm_base: base,
                    },
                    Arc::new(SystemClock),
                )
                .expect("client");

                let outcome = client
                    .fetch_full_live_catalog_checked(GameDataLocale::En)
                    .await;
                server.abort();
                outcome
            };

            // Negative case: ONLY `ExportSentinels` is missing (WFCD, WFM, and all other manifests succeed).
            let missing = run_case(false).await;
            assert!(missing.relics_complete, "WFCD fixture must succeed independently");
            assert!(
                !missing.items_complete,
                "omitting ExportSentinels alone must prevent full item replacement"
            );
            assert_eq!(missing.failed_sources, vec!["ExportSentinels".to_owned()]);

            // Positive control: restoring `ExportSentinels` with the exact same fixtures makes it complete.
            let complete = run_case(true).await;
            assert!(
                complete.is_fully_complete(),
                "restoring ExportSentinels must yield a complete catalog; failed: {:?}",
                complete.failed_sources
            );
        });
    }
}
