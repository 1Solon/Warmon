//! Standalone direct upstream sync, World State, `warframe.market` v2/v1 + WebSocket,
//! Warframe API, Icon Cache, and SSRF-safe webhook clients.

pub mod catalog_sync;
pub mod icon_cache;
pub mod kim_client;
pub mod warframe_api;
pub mod webhook;
pub mod wfm_client;
pub mod wfm_socket;
pub mod world_state;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub use catalog_sync::{
    CatalogEndpoints, CatalogSyncClient, LiveCatalogFetchOutcome, decompress_de_lzma,
    parse_arbi_schedule_txt, parse_wfcd_relics, parse_wiki_baro_trades, parse_wiki_vendor_weapons,
    scrub_de_control_chars,
};
pub use icon_cache::{
    FetchedIcon, ICON_CACHE_MAX_BYTES, IconCdnEndpoints, IconFetcher, MAX_ICON_HTTP_BYTES,
    MAX_ICON_RAW_DIM, MAX_ICON_THUMB_DIM, OFFICIAL_WARFRAME_UI_ICONS,
    compact_oversized_cached_icons, detect_image_ext, downscale_png_if_oversized,
};
pub use kim_client::{KIM_CACHE_TTL_MS, KIM_DEFAULT_BASE_URL, KimClient, KimEndpoints};
pub use warframe_api::{
    InventoryPollFailure, MAX_INVENTORY_HTTP_BYTES, MAX_PROFILE_HTTP_BYTES,
    PROFILE_MIN_INTERVAL_MS, WarframeApiClient, WarframeApiEndpoints, inventory_poll_backoff_ms,
};
pub use webhook::{
    MAX_WEBHOOK_QUEUE_LEN, MAX_WEBHOOK_TARGETS, QueuedWebhookItem, WEBHOOK_CIRCUIT_BREAKER_STRIKES,
    WebhookClient, build_safe_discord_payload, is_public_unicast_ip, validate_resolved_addrs,
    validate_webhook_url_syntax,
};
pub use wfm_client::{RequestPriority, TokenRotationHook, WFM_BASE_URL, WfmAuthSession, WfmClient};
pub use wfm_socket::{
    WFM_WS_MAX_AUTH_STRIKES, WFM_WS_MAX_PAYLOAD, WFM_WS_PING_INTERVAL_SECS,
    WFM_WS_STABLE_AUTH_RESET_SECS, WFM_WS_URL, WfmSocketBackoff, WfmSocketEvent,
    encode_auth_signin_cmd, encode_status_set_cmd, parse_wfm_socket_frame, run_wfm_socket_once,
};
pub use world_state::{
    ChallengeDictCache, WorldStateClient, WorldStateEndpoints, extract_active_baro_visit,
    parse_de_date_ms, world_state_poll_interval_ms,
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

/// Stream an HTTP response body into memory while enforcing a hard decoded byte cap
/// incrementally before full allocation (protecting against chunked or compressed bombs).
pub async fn read_response_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, NetworkError> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(NetworkError::Upstream {
            status: 413,
            message: format!("{label} Content-Length {len} exceeded {max_bytes} byte cap"),
        });
    }
    let initial_cap = resp
        .content_length()
        .and_then(|l| usize::try_from(l).ok())
        .map_or(0, |l| l.min(max_bytes).min(1024 * 1024));
    let mut out = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp.chunk().await? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(NetworkError::Upstream {
                status: 413,
                message: format!("{label} response exceeded {max_bytes} byte cap"),
            });
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Stream a UTF-8 HTTP response body into memory with an explicit hard byte limit.
pub async fn read_text_bounded(
    resp: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> Result<String, NetworkError> {
    let bytes = read_response_bounded(resp, max_bytes, label).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Stream and parse a JSON HTTP response body with an explicit hard byte limit.
pub async fn read_json_bounded<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> Result<T, NetworkError> {
    let bytes = read_response_bounded(resp, max_bytes, label).await?;
    Ok(serde_json::from_slice(&bytes)?)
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
                sol_nodes_url: String::new(),
                public_export_plus_base: String::new(),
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
                sol_nodes_url: String::new(),
                public_export_plus_base: String::new(),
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

        let mut png_buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([212, 168, 67, 255]),
        ))
        .write_to(&mut png_buf, image::ImageFormat::Png)
        .expect("encode test png");
        let png_bytes = png_buf.into_inner();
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

    #[tokio::test]
    async fn wfm_client_single_flight_jwt_rotation_429_fast_fail_turnstile_and_quirks() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomOrd};
        use warmon_domain::{MarketSlug, MarketVariant};

        let hit_count = Arc::new(AtomicUsize::new(0));
        let hit_count_srv = Arc::clone(&hit_count);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = Arc::clone(&hit_count_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    let (status, extra_hdrs, ct, body) = if path
                        .starts_with("/v2/orders/item/ash_prime_set/top")
                    {
                        hits.fetch_add(1, AtomOrd::SeqCst);
                        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                        (
                            200,
                            "Authorization: JWT rotated-jwt-42\r\n",
                            "application/json",
                            r#"{"data":{"sell":[{"id":"o1","platinum":75,"quantity":2,"perTrade":1,"user":{"slug":"alice","status":"ingame"}}],"buy":[]}}"#.to_owned(),
                        )
                    } else if path == "/v1/items/ash_prime_set/statistics" {
                        (
                            200,
                            "",
                            "application/json",
                            r#"{"payload":{"statistics_closed":{"90days":[
                                {"datetime":"2026-01-01T00:00:00Z","volume":20,"median":70.0,"wa_price":71.0},
                                {"datetime":"2026-01-02T00:00:00Z","volume":25,"median":72.0,"wa_price":72.5},
                                {"datetime":"2026-01-03T00:00:00Z","volume":1,"median":9999.0,"wa_price":9999.0}
                            ]}}}"#.to_owned(),
                        )
                    } else if path.starts_with("/v1/auctions/search") {
                        hits.fetch_add(1, AtomOrd::SeqCst);
                        (
                            200,
                            "",
                            "application/json",
                            r#"{"payload":{"auctions":[]}}"#.to_owned(),
                        )
                    } else if path == "/v1/auctions/create" {
                        // Verify explicit `buyout_price: null` in request body.
                        assert!(
                            req.contains("\"buyout_price\":null"),
                            "must serialize null buyout_price: {req}"
                        );
                        (
                            200,
                            "",
                            "application/json",
                            r#"{"payload":{"auction":{"id":"a1"}}}"#.to_owned(),
                        )
                    } else if path.starts_with("/v2/orders/item/cf_item/top") {
                        (
                            403,
                            "cf-mitigated: challenge\r\n",
                            "text/html",
                            "<html>challenge</html>".to_owned(),
                        )
                    } else if path.starts_with("/v2/orders/item/rate_limit/top") {
                        (
                            429,
                            "Retry-After: 45\r\n",
                            "application/json",
                            "{}".to_owned(),
                        )
                    } else {
                        (404, "", "text/plain", "not found".to_owned())
                    };
                    let header = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: {ct}\r\n{extra_hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                });
            }
        });

        let rotated_tokens = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rot_clone = Arc::clone(&rotated_tokens);
        let clock = Arc::new(FakeClock::new(100_000));
        let client = WfmClient::new(
            format!("http://{addr}"),
            clock.clone(),
            Some(Arc::new(move |tok| {
                rot_clone.lock().expect("lock").push(tok);
            })),
        )
        .expect("wfm client");
        client
            .set_session(Some(WfmAuthSession {
                jwt: "initial-jwt".into(),
                market_slug: "tenno".into(),
                device_id: "dev1".into(),
            }))
            .await;

        let ash = MarketVariant::new(MarketSlug::new("ash_prime_set").expect("slug"), None, None);
        // Single-flight coalescing: two concurrent calls hit server only once + trigger JWT rotation.
        let (r1, r2) = tokio::join!(
            client.fetch_top_orders(&ash, RequestPriority::P1VisibleViewport),
            client.fetch_top_orders(&ash, RequestPriority::P1VisibleViewport),
        );
        assert_eq!(r1.expect("r1").live_min_sell, Some(75));
        assert_eq!(r2.expect("r2").live_min_sell, Some(75));
        assert_eq!(
            hit_count.load(AtomOrd::SeqCst),
            1,
            "single-flight must coalesce"
        );
        assert_eq!(
            client.current_jwt().await.as_deref(),
            Some("rotated-jwt-42")
        );
        assert_eq!(
            rotated_tokens.lock().expect("lock").as_slice(),
            ["rotated-jwt-42"]
        );

        // 10x-median outlier rejection on /v1/items/{slug}/statistics.
        let stats = client.fetch_item_statistics(&ash).await.expect("stats");
        assert_eq!(stats.len(), 2, "9999p fake-close outlier must be rejected");

        // Explicit `buyout_price: null` on open-bid Riven auction creation.
        let _ = client
            .create_riven_contract("torid", 500, None, false)
            .await
            .expect("create riven");

        // Riven 10-minute cache avoids second HTTP call.
        clock.advance(2_000);
        hit_count.store(0, AtomOrd::SeqCst);
        let pos = vec!["critical_chance".to_owned()];
        let _ = client
            .search_riven_auctions("torid", &pos, Some("zoom"), "price_asc")
            .await
            .expect("riven 1");
        let _ = client
            .search_riven_auctions("torid", &pos, Some("zoom"), "price_asc")
            .await
            .expect("riven 2 cached");
        assert_eq!(
            hit_count.load(AtomOrd::SeqCst),
            1,
            "riven cache must serve second call"
        );

        // Cloudflare Turnstile detection.
        clock.advance(2_000);
        let cf_item = MarketVariant::new(MarketSlug::new("cf_item").expect("slug"), None, None);
        assert!(matches!(
            client
                .fetch_top_orders(&cf_item, RequestPriority::P0OverlayOrMutation)
                .await,
            Err(NetworkError::CloudflareChallenge)
        ));

        // Global 429 gate + P0 fast-fail when Retry-After > 10s.
        clock.advance(2_000);
        let rl_item = MarketVariant::new(MarketSlug::new("rate_limit").expect("slug"), None, None);
        assert!(matches!(
            client
                .fetch_top_orders(&rl_item, RequestPriority::P0OverlayOrMutation)
                .await,
            Err(NetworkError::RateLimited {
                retry_after_ms: 45_000
            })
        ));
        // Subsequent P0 call immediately fast-fails from the global 429 gate without waiting!
        assert!(matches!(
            client
                .fetch_top_orders(&ash, RequestPriority::P0OverlayOrMutation)
                .await,
            Err(NetworkError::RateLimited { .. })
        ));

        server.abort();
    }

    #[tokio::test]
    async fn wfm_socket_negotiates_subprotocol_presence_hold_and_three_strike_auth() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        use warmon_domain::WfmStatus;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let addr = listener.local_addr().expect("addr");

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    assert_eq!(
                        req.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()),
                        Some("wfm")
                    );
                    assert_eq!(
                        req.headers().get("origin").and_then(|v| v.to_str().ok()),
                        Some("https://warframe.market")
                    );
                    resp.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        tokio_tungstenite::tungstenite::http::HeaderValue::from_static("wfm"),
                    );
                    Ok(resp)
                },
            )
            .await
            .expect("handshake");

            let (mut write, mut read) = ws.split();
            // 1. Expect auth signIn.
            let first = read.next().await.expect("msg").expect("ok");
            assert!(
                first
                    .to_text()
                    .expect("text")
                    .contains("@wfm|cmd/auth/signIn")
            );
            write
                .send(Message::Text(
                    r#"{"route":"@wfm|cmd/auth/signIn:ok"}"#.into(),
                ))
                .await
                .expect("send ok");

            // 2. Expect Presence Hold status/set command.
            let second = read.next().await.expect("msg2").expect("ok");
            assert!(
                second
                    .to_text()
                    .expect("text")
                    .contains("@wfm|cmd/status/set")
            );
            write
                .send(Message::Text(
                    r#"{"route":"@wfm|cmd/status/set:ok","payload":{"status":"ingame","statusUntil":999999}}"#
                        .into(),
                ))
                .await
                .expect("send status");
            write
                .send(Message::Text(
                    r#"{"route":"@wfm|event/messages/new","payload":{"sender":"BuyerTenno","message":"wtb ash"}}"#
                        .into(),
                ))
                .await
                .expect("send dm");
            let _ = write.close().await;
        });

        let (out_tx, out_rx) = tokio::sync::mpsc::channel(8);
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(16);
        out_tx
            .send(encode_status_set_cmd(WfmStatus::Ingame, Some(3600)))
            .await
            .expect("send cmd");

        let mut backoff = WfmSocketBackoff::default();
        run_wfm_socket_once(
            &format!("ws://{addr}/socket"),
            "jwt-123",
            out_rx,
            ev_tx,
            &mut backoff,
        )
        .await
        .expect("ws session");

        let mut events = Vec::new();
        while let Ok(ev) = ev_rx.try_recv() {
            events.push(ev);
        }
        assert!(events.contains(&WfmSocketEvent::Connected));
        assert!(events.contains(&WfmSocketEvent::AuthSucceeded));
        assert!(events.iter().any(|e| matches!(
            e,
            WfmSocketEvent::PresenceUpdated(p) if p.status == WfmStatus::Ingame && p.expires_at_ms == Some(999_999)
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            WfmSocketEvent::DirectMessage { sender, .. } if sender == "BuyerTenno"
        )));

        // Verify backoff reset ONLY after 60s stable auth + 3-strike auth hard-stop.
        let mut b = WfmSocketBackoff::default();
        assert_eq!(b.next_delay_secs(), 1);
        assert_eq!(b.next_delay_secs(), 2);
        b.record_stable_session(30);
        assert_eq!(b.next_delay_secs(), 4, "must NOT reset under 60s");
        b.record_stable_session(60);
        assert_eq!(b.next_delay_secs(), 1, "must reset at >= 60s");
        assert!(!b.record_auth_error());
        assert!(!b.record_auth_error());
        assert!(
            b.record_auth_error(),
            "3rd consecutive auth error must hard-stop"
        );

        server.abort();
    }

    #[tokio::test]
    async fn webhook_client_rejects_http_302_redirect_under_policy_none() {
        let mut routes = HashMap::new();
        routes.insert(
            "/redirect-hook".to_owned(),
            (302, "text/plain".to_owned(), b"redirecting".to_vec()),
        );
        let (base, server) = spawn_mock_http(routes).await;
        let parsed = url::Url::parse(&format!("{base}/redirect-hook")).expect("url");
        let addr: std::net::SocketAddr = format!(
            "{}:{}",
            parsed.host_str().expect("host"),
            parsed.port_or_known_default().expect("port")
        )
        .parse()
        .expect("sockaddr");

        let client = WebhookClient::new();
        let res = client
            .post_to_pinned_addrs(
                "t-redir",
                &parsed,
                parsed.host_str().expect("host"),
                &[addr],
                &serde_json::json!({"content": "hi"}),
            )
            .await;
        assert!(
            matches!(res, Err(NetworkError::SsrfRejected(_))),
            "302 redirect MUST be rejected under Policy::none()"
        );
        server.abort();
    }
}
