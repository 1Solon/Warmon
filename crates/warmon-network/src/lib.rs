//! Standalone direct upstream sync, World State, `warframe.market` v2/v1 + WebSocket,
//! Warframe API, Icon Cache, and SSRF-safe webhook clients.

pub mod catalog_sync;
pub mod icon_cache;
pub mod warframe_api;
pub mod world_state;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub use catalog_sync::{
    CatalogEndpoints, CatalogSyncClient, decompress_de_lzma, parse_arbi_schedule_txt,
    parse_wfcd_relics, parse_wiki_baro_trades, parse_wiki_vendor_weapons, scrub_de_control_chars,
};
pub use icon_cache::{
    FetchedIcon, ICON_CACHE_MAX_BYTES, IconCdnEndpoints, IconFetcher, detect_image_ext,
};
pub use warframe_api::{
    InventoryPollFailure, MAX_INVENTORY_HTTP_BYTES, MAX_PROFILE_HTTP_BYTES,
    PROFILE_MIN_INTERVAL_MS, WarframeApiClient, WarframeApiEndpoints, inventory_poll_backoff_ms,
};
pub use world_state::{
    WorldStateClient, WorldStateEndpoints, extract_active_baro_visit, parse_de_date_ms,
    world_state_poll_interval_ms,
};

/// Shared deterministic clock seam for `warmon-network` and `warmon-app`.
pub trait Clock: Send + Sync {
    /// Current UTC epoch time in milliseconds.
    fn now_ms(&self) -> u64;
}

/// Production system wall-clock implementation.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

/// Controllable deterministic clock for headless unit and integration tests.
#[derive(Debug)]
pub struct FakeClock {
    now_ms: AtomicU64,
}

impl FakeClock {
    pub fn new(start_ms: u64) -> Self {
        Self {
            now_ms: AtomicU64::new(start_ms),
        }
    }

    pub fn set(&self, now_ms: u64) {
        self.now_ms.store(now_ms, Ordering::SeqCst);
    }

    pub fn advance(&self, delta_ms: u64) -> u64 {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

/// Network-layer error type.
#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("http transport error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("url parse error: {0}")]
    Url(#[from] url::ParseError),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("rate limited; retry after {retry_after_ms} ms")]
    RateLimited { retry_after_ms: u64 },
    #[error("cloudflare challenge detected")]
    CloudflareChallenge,
    #[error("upstream error ({status}): {message}")]
    Upstream { status: u16, message: String },
    #[error("ssrf policy rejected url: {0}")]
    SsrfRejected(String),
}

/// Live connectivity and rate-budget telemetry snapshot published to UI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkHealth {
    pub offline: bool,
    pub wfm_retry_after_ms: Option<u64>,
    pub cloudflare_challenge_active: bool,
    pub wfm_auth_expired: bool,
    pub wfm_socket_connected: bool,
    pub hydration_queue_depth: usize,
    pub last_catalog_sync_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use warmon_domain::GameDataLocale;

    /// Tiny in-process `127.0.0.1` mock HTTP server for deterministic headless tests.
    async fn spawn_mock_http(
        routes: HashMap<String, (u16, String, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let routes = Arc::new(routes);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let routes = Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, content_type, body) = routes
                        .get(path)
                        .cloned()
                        .unwrap_or_else(|| (404, "text/plain".to_owned(), b"not found".to_vec()));
                    let header = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn fake_clock_advances_deterministically() {
        let clock = FakeClock::new(1_000);
        assert_eq!(clock.now_ms(), 1_000);
        assert_eq!(clock.advance(500), 1_500);
        assert_eq!(clock.now_ms(), 1_500);
    }

    #[test]
    fn de_lzma_header_patch_and_control_char_scrubbing_work() {
        let payload = b"ExportWarframes_en.json!abc\r\nExportWeapons_en.json!def\r\n";
        let mut compressed = Vec::new();
        lzma_rs::lzma_compress(&mut std::io::Cursor::new(payload), &mut compressed)
            .expect("compress");
        // Corrupt header bytes [5..13] to a bogus size (like DE's real Public Export files).
        compressed[5..13].copy_from_slice(&0x0000_0000_DEAD_BEEFu64.to_le_bytes());

        let decoded = decompress_de_lzma(&compressed).expect("patched lzma decompress");
        assert_eq!(decoded, payload);

        let dirty = "{\"name\":\"Excalibur\x01\x07Prime\"}";
        let scrubbed = scrub_de_control_chars(dirty);
        let parsed: serde_json::Value = serde_json::from_str(&scrubbed).expect("valid json");
        assert_eq!(parsed["name"], "Excalibur  Prime");
    }

    #[test]
    fn wfcd_relics_applies_vaulted_flag_patch() {
        let json = r#"[
          {"name":"Lith A1 Intact","uniqueName":"/Lotus/StoreItems/Types/Game/Projections/LithA1","vaulted":true,"drops":[],"rewards":[]},
          {"name":"Meso B1 Intact","uniqueName":"/Lotus/Types/Game/Projections/MesoB1","vaulted":true,"drops":[{"location":"Void/Ukko"}],"rewards":[]}
        ]"#;
        let relics = parse_wfcd_relics(json).expect("parse relics");
        assert_eq!(relics.len(), 2);
        assert!(relics[0].vaulted, "vaulted && drops.is_empty() -> vaulted");
        assert_eq!(
            relics[0].relic_path.as_str(),
            "/Lotus/Types/Game/Projections/LithA1"
        );
        assert!(
            !relics[1].vaulted,
            "vaulted=true with non-empty drops -> NOT vaulted"
        );
    }

    #[tokio::test]
    async fn world_state_parses_de_html_and_falls_back_to_warframestat() {
        let now_ms: u64 = 1_765_000_000_000;
        let clock = Arc::new(FakeClock::new(now_ms));

        let de_body = serde_json::json!({
            "ActiveMissions": [{
                "_id": {"$oid": "aaa"},
                "Node": "SolNode181",
                "MissionType": "MT_CAPTURE",
                "Modifier": "VoidT2",
                "Hard": true,
                "Activation": {"$date": {"$numberLong": (now_ms - 10_000).to_string()}},
                "Expiry": {"$date": {"$numberLong": (now_ms + 600_000).to_string()}}
            }],
            "VoidTraders": [{
                "Node": "SaturnHUB",
                "Activation": {"$date": {"$numberLong": (now_ms - 60_000).to_string()}},
                "Expiry": {"$date": {"$numberLong": (now_ms + 3_600_000).to_string()}},
                "Manifest": [{
                    "ItemType": "/Lotus/StoreItems/Upgrades/Mods/PrimedFlow",
                    "PrimePrice": 350,
                    "RegularPrice": 110_000
                }]
            }],
            "SeasonInfo": {
                "Season": 7,
                "Phase": 1,
                "Expiry": {"$date": {"$numberLong": (now_ms + 86_400_000).to_string()}},
                "ActiveChallenges": [
                    {"_id": {"$oid": "old"}, "Challenge": "/Lotus/OldAct", "Expiry": {"$date": {"$numberLong": (now_ms - 1).to_string()}}},
                    {"_id": {"$oid": "live"}, "Challenge": "/Lotus/LiveAct", "Daily": true, "Expiry": {"$date": {"$numberLong": (now_ms + 50_000).to_string()}}}
                ]
            },
            "Invasions": []
        });

        let mut routes = HashMap::new();
        routes.insert(
            "/worldState.php".to_owned(),
            (
                200,
                "text/html".to_owned(),
                de_body.to_string().into_bytes(),
            ),
        );
        let (base, server) = spawn_mock_http(routes).await;

        let client = WorldStateClient::new(
            WorldStateEndpoints {
                de_worldstate_url: format!("{base}/worldState.php"),
                bounty_cycle_url: format!("{base}/bounty-404"),
                warframestat_base: format!("{base}/wfstat"),
            },
            clock.clone(),
        )
        .expect("client");

        let (snap, baro_visit) = client.fetch().await.expect("fetch de");
        assert_eq!(snap.source, "de-worldstate");
        assert_eq!(snap.fissures.len(), 1);
        assert_eq!(snap.fissures[0].tier, "Meso");
        assert!(snap.fissures[0].steel_path);
        assert_eq!(
            snap.nightwave.as_ref().expect("nw").active_acts.len(),
            1,
            "expired Nightwave acts must be filtered"
        );
        let visit = baro_visit.expect("active baro visit accrued");
        assert_eq!(
            visit.items[0].internal_path.as_str(),
            "/Lotus/Upgrades/Mods/PrimedFlow"
        );
        server.abort();

        // Fallback test when DE returns 503.
        let mut fb_routes = HashMap::new();
        fb_routes.insert(
            "/worldState.php".to_owned(),
            (503, "text/plain".to_owned(), b"down".to_vec()),
        );
        fb_routes.insert(
            "/wfstat/voidTrader".to_owned(),
            (
                200,
                "application/json".to_owned(),
                br#"{"active":true,"location":"Larunda Relay","inventory":[{"item":"Primed Continuity","uniqueName":"/Lotus/StoreItems/Upgrades/Mods/PrimedContinuity","ducats":350,"credits":100000}]}"#.to_vec(),
            ),
        );
        fb_routes.insert(
            "/wfstat/invasions".to_owned(),
            (200, "application/json".to_owned(), b"[]".to_vec()),
        );
        let (fb_base, fb_server) = spawn_mock_http(fb_routes).await;
        let fb_client = WorldStateClient::new(
            WorldStateEndpoints {
                de_worldstate_url: format!("{fb_base}/worldState.php"),
                bounty_cycle_url: format!("{fb_base}/bounty-404"),
                warframestat_base: format!("{fb_base}/wfstat"),
            },
            clock,
        )
        .expect("fb client");
        let (fb_snap, fb_visit) = fb_client.fetch().await.expect("fetch fallback");
        assert_eq!(fb_snap.source, "warframestat-fallback");
        assert!(fb_visit.is_some());
        fb_server.abort();
    }

    #[tokio::test]
    async fn catalog_client_fetches_patched_lzma_and_icon_fallback() {
        let payload = b"ExportWarframes_en.json!1234\n";
        let mut compressed = Vec::new();
        lzma_rs::lzma_compress(&mut std::io::Cursor::new(payload), &mut compressed)
            .expect("compress");
        compressed[5..13].fill(0xAA);

        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        let mut routes = HashMap::new();
        routes.insert(
            "/de/index_en.txt.lzma".to_owned(),
            (200, "application/octet-stream".to_owned(), compressed),
        );
        routes.insert(
            "/wfcd/img/ash-prime.png".to_owned(),
            (200, "image/png".to_owned(), png_bytes),
        );
        let (base, server) = spawn_mock_http(routes).await;

        let client = CatalogSyncClient::new(
            CatalogEndpoints {
                de_origin_base: format!("{base}/de"),
                ..Default::default()
            },
            Arc::new(FakeClock::new(1000)),
        )
        .expect("catalog client");
        let (manifests, _) = client
            .fetch_de_index(GameDataLocale::En, None)
            .await
            .expect("fetch index")
            .expect("not 304");
        assert_eq!(manifests, vec!["ExportWarframes_en.json!1234"]);

        // Icon 3-tier fallback: DE 404 -> browse 404 -> WFCD 200 PNG.
        let icon_fetcher = IconFetcher::new(IconCdnEndpoints {
            de_content_base: format!("{base}/de-404"),
            browse_wf_base: format!("{base}/browse-404"),
            wfcd_img_base: format!("{base}/wfcd/img"),
        })
        .expect("icon fetcher");
        let tmp = std::env::temp_dir().join("warmon-test-icons");
        let icon = icon_fetcher
            .fetch_icon(
                &tmp,
                Some("missing.png"),
                Some("missing.png"),
                Some("ash-prime.png"),
            )
            .await
            .expect("icon fetch")
            .expect("found icon");
        assert_eq!(icon.ext, "png");
        assert!(icon.path.exists());
        let _ = std::fs::remove_dir_all(&tmp);
        server.abort();
    }
}
