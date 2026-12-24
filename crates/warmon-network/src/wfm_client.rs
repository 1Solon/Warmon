//! Standalone hybrid `warframe.market` v2/v1 client (`ADR-0004`, `03-standalone-sync-and-wfm.md`):
//! - Global `2.5 req/s` token bucket (`burst 5`, `max 3` in-flight / `max 2` background)
//! - `P0 > P1 > P2 > P3` priority ordering + single-flight read coalescing
//! - Global `429 Retry-After` gate (`[1s, 5m]`, default `30s`, `P0` fast-fail `> 10s`)
//! - Dedicated `12 req/min` (`burst 3`) Riven `/v1/auctions/search` sub-bucket + `10 min` cache
//! - Pure native auth (`auth_type: header`) + silent `Authorization` JWT rotation + Cloudflare Turnstile detection
//! - WFM v2/v1 quirk encapsulation (`perTrade`, `rank=0`, `buyout_price: null`, `10x`-median outlier filter)

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::Value;
use tokio::sync::{Mutex, Notify, Semaphore};
use warmon_domain::{
    MarketSlug, MarketVariant, MyMarketOrder, PriceHistoryDay, PriceSnapshot, WfmOrderSummary,
};

use crate::catalog_sync::WARMON_USER_AGENT;
use crate::{Clock, NetworkError, SystemClock};

pub const WFM_BASE_URL: &str = "https://api.warframe.market";
const GLOBAL_RATE_PER_SEC: f64 = 2.5;
const GLOBAL_BURST: f64 = 5.0;
const RIVEN_RATE_PER_SEC: f64 = 12.0 / 60.0;
const RIVEN_BURST: f64 = 3.0;
const P0_FAST_FAIL_THRESHOLD_MS: u64 = 10_000;
const RIVEN_CACHE_TTL_MS: u64 = 10 * 60 * 1_000;
const RIVEN_CACHE_MAX_KEYS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RequestPriority {
    P0OverlayOrMutation = 0,
    P1VisibleViewport = 1,
    P2BackgroundTrickle = 2,
    P3OnDemand = 3,
}

#[derive(Debug)]
struct TokenBucketState {
    tokens: f64,
    last_refill_ms: u64,
    rate_limit_until_ms: u64,
}

impl TokenBucketState {
    fn new(now_ms: u64, burst: f64) -> Self {
        Self {
            tokens: burst,
            last_refill_ms: now_ms,
            rate_limit_until_ms: 0,
        }
    }

    fn refill(&mut self, now_ms: u64, rate_per_sec: f64, burst: f64) {
        if now_ms <= self.last_refill_ms {
            return;
        }
        // Pause refill across active global 429 gate (`tokens = min(tokens, 1)` on wake).
        if now_ms < self.rate_limit_until_ms {
            self.last_refill_ms = now_ms;
            self.tokens = self.tokens.min(1.0);
            return;
        }
        let effective_start = self.last_refill_ms.max(self.rate_limit_until_ms);
        let elapsed_sec = (now_ms.saturating_sub(effective_start) as f64) / 1_000.0;
        self.tokens = (self.tokens + elapsed_sec * rate_per_sec).min(burst);
        self.last_refill_ms = now_ms;
    }

    fn set_429_gate(&mut self, now_ms: u64, retry_after_ms: u64) {
        let clamped = retry_after_ms.clamp(1_000, 300_000);
        let until = now_ms.saturating_add(clamped);
        if until > self.rate_limit_until_ms {
            self.rate_limit_until_ms = until;
        }
        self.tokens = self.tokens.min(1.0);
    }

    fn try_take(&mut self, now_ms: u64, rate_per_sec: f64, burst: f64) -> Result<(), u64> {
        self.refill(now_ms, rate_per_sec, burst);
        if now_ms < self.rate_limit_until_ms {
            return Err(self.rate_limit_until_ms - now_ms);
        }
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Ok(())
        } else {
            let needed = 1.0 - self.tokens;
            let wait_ms = ((needed / rate_per_sec) * 1_000.0).ceil() as u64;
            Err(wait_ms.max(10))
        }
    }
}

#[derive(Debug, Clone)]
pub struct WfmAuthSession {
    pub jwt: String,
    pub market_slug: String,
    pub device_id: String,
}

type InflightResult = Result<Value, String>;
type SingleFlightSlot = (Arc<Notify>, Arc<Mutex<Option<InflightResult>>>);
type SingleFlightMap = Arc<Mutex<HashMap<String, SingleFlightSlot>>>;

#[derive(Clone)]
struct RivenCacheEntry {
    stored_at_ms: u64,
    payload: Value,
}

/// Callback invoked whenever any WFM `2xx` response rotates the `Authorization` JWT header.
pub type TokenRotationHook = Arc<dyn Fn(String) + Send + Sync>;

#[derive(Clone)]
pub struct WfmClient {
    http: reqwest::Client,
    base_url: String,
    clock: Arc<dyn Clock>,
    global_bucket: Arc<Mutex<TokenBucketState>>,
    riven_bucket: Arc<Mutex<TokenBucketState>>,
    total_inflight: Arc<Semaphore>,
    bg_inflight: Arc<Semaphore>,
    single_flight: SingleFlightMap,
    riven_cache: Arc<Mutex<HashMap<String, RivenCacheEntry>>>,
    session: Arc<Mutex<Option<WfmAuthSession>>>,
    on_token_rotated: Option<TokenRotationHook>,
}

impl WfmClient {
    pub fn new(
        base_url: impl Into<String>,
        clock: Arc<dyn Clock>,
        on_token_rotated: Option<TokenRotationHook>,
    ) -> Result<Self, NetworkError> {
        let mut headers = HeaderMap::new();
        headers.insert("Platform", HeaderValue::from_static("pc"));
        headers.insert("Language", HeaderValue::from_static("en"));
        headers.insert("Crossplay", HeaderValue::from_static("true"));
        let http = reqwest::Client::builder()
            .user_agent(WARMON_USER_AGENT)
            .default_headers(headers)
            .timeout(Duration::from_secs(20))
            .build()?;
        let now = clock.now_ms();
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            clock,
            global_bucket: Arc::new(Mutex::new(TokenBucketState::new(now, GLOBAL_BURST))),
            riven_bucket: Arc::new(Mutex::new(TokenBucketState::new(now, RIVEN_BURST))),
            total_inflight: Arc::new(Semaphore::new(3)),
            bg_inflight: Arc::new(Semaphore::new(2)),
            single_flight: Arc::new(Mutex::new(HashMap::new())),
            riven_cache: Arc::new(Mutex::new(HashMap::new())),
            session: Arc::new(Mutex::new(None)),
            on_token_rotated,
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(WFM_BASE_URL, Arc::new(SystemClock), None)
    }

    pub async fn set_session(&self, session: Option<WfmAuthSession>) {
        *self.session.lock().await = session;
    }

    pub async fn current_jwt(&self) -> Option<String> {
        self.session.lock().await.as_ref().map(|s| s.jwt.clone())
    }

    /// Trigger the global `429 Retry-After` gate explicitly (useful for tests & health reporting).
    pub async fn apply_global_429(&self, retry_after_ms: u64) {
        let now = self.clock.now_ms();
        self.global_bucket
            .lock()
            .await
            .set_429_gate(now, retry_after_ms);
    }

    async fn acquire_budget(
        &self,
        priority: RequestPriority,
        use_riven_sub_bucket: bool,
    ) -> Result<(), NetworkError> {
        loop {
            let now = self.clock.now_ms();
            let global_wait = {
                let mut g = self.global_bucket.lock().await;
                g.try_take(now, GLOBAL_RATE_PER_SEC, GLOBAL_BURST).err()
            };
            if let Some(wait_ms) = global_wait {
                if priority == RequestPriority::P0OverlayOrMutation
                    && wait_ms > P0_FAST_FAIL_THRESHOLD_MS
                {
                    return Err(NetworkError::RateLimited {
                        retry_after_ms: wait_ms,
                    });
                }
                tokio::time::sleep(Duration::from_millis(wait_ms.min(250))).await;
                continue;
            }
            if use_riven_sub_bucket {
                let riven_wait = {
                    let mut r = self.riven_bucket.lock().await;
                    r.try_take(now, RIVEN_RATE_PER_SEC, RIVEN_BURST).err()
                };
                if let Some(wait_ms) = riven_wait {
                    if wait_ms > P0_FAST_FAIL_THRESHOLD_MS {
                        return Err(NetworkError::RateLimited {
                            retry_after_ms: wait_ms,
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(wait_ms.min(250))).await;
                    continue;
                }
            }
            return Ok(());
        }
    }

    async fn execute_json(
        &self,
        method: reqwest::Method,
        path_and_query: &str,
        priority: RequestPriority,
        body: Option<Value>,
        use_riven_sub_bucket: bool,
        allow_5xx_retry: bool,
    ) -> Result<Value, NetworkError> {
        let _bg_permit = if priority >= RequestPriority::P2BackgroundTrickle {
            Some(
                self.bg_inflight
                    .acquire()
                    .await
                    .map_err(|_| NetworkError::Upstream {
                        status: 0,
                        message: "wfm bg semaphore closed".into(),
                    })?,
            )
        } else {
            None
        };
        let _total_permit =
            self.total_inflight
                .acquire()
                .await
                .map_err(|_| NetworkError::Upstream {
                    status: 0,
                    message: "wfm total semaphore closed".into(),
                })?;

        let url = format!("{}{path_and_query}", self.base_url);
        let max_attempts = if allow_5xx_retry { 3 } else { 1 };

        for attempt in 0..max_attempts {
            self.acquire_budget(priority, use_riven_sub_bucket).await?;
            let mut req = self.http.request(method.clone(), &url);
            if let Some(jwt) = self.current_jwt().await {
                req = req.header(AUTHORIZATION, format!("JWT {jwt}"));
            }
            if let Some(ref payload) = body {
                req = req.header(CONTENT_TYPE, "application/json").json(payload);
            }

            let resp = req.send().await?;
            let status = resp.status().as_u16();

            // Cloudflare Turnstile detection (`cf-mitigated: challenge` or 403 HTML challenge).
            let cf_mitigated = resp
                .headers()
                .get("cf-mitigated")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("challenge"));
            let is_html = resp
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.contains("text/html"));
            if cf_mitigated || (status == 403 && is_html) {
                return Err(NetworkError::CloudflareChallenge);
            }

            if status == 429 {
                let ra_ms = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map_or(30_000, |s| s * 1_000);
                self.apply_global_429(ra_ms).await;
                if priority == RequestPriority::P0OverlayOrMutation
                    && ra_ms > P0_FAST_FAIL_THRESHOLD_MS
                {
                    return Err(NetworkError::RateLimited {
                        retry_after_ms: ra_ms,
                    });
                }
                if attempt + 1 < max_attempts {
                    continue;
                }
                return Err(NetworkError::RateLimited {
                    retry_after_ms: ra_ms,
                });
            }

            // Silent JWT token rotation on EVERY 2xx `Authorization` header!
            if (200..300).contains(&status) {
                if let Some(rot_hdr) = resp
                    .headers()
                    .get(AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                {
                    let rotated = rot_hdr
                        .strip_prefix("JWT ")
                        .or_else(|| rot_hdr.strip_prefix("Bearer "))
                        .unwrap_or(rot_hdr)
                        .trim()
                        .to_owned();
                    if !rotated.is_empty() {
                        if let Some(sess) = self.session.lock().await.as_mut() {
                            sess.jwt.clone_from(&rotated);
                        }
                        if let Some(ref hook) = self.on_token_rotated {
                            hook(rotated);
                        }
                    }
                }
                let json: Value =
                    crate::read_json_bounded(resp, 8 * 1024 * 1024, "WFM response").await?;
                return Ok(json);
            }

            if status >= 500 && attempt + 1 < max_attempts {
                tokio::time::sleep(Duration::from_millis(100 * (attempt as u64 + 1))).await;
                continue;
            }

            let msg = crate::read_text_bounded(resp, 64 * 1024, "WFM error")
                .await
                .unwrap_or_default();
            return Err(NetworkError::Upstream {
                status,
                message: msg,
            });
        }

        Err(NetworkError::Upstream {
            status: 503,
            message: "WFM request retries exhausted".into(),
        })
    }

    /// Single-flight coalesced GET so identical concurrent reads share one HTTP request.
    async fn single_flight_get(
        &self,
        key: String,
        path_and_query: &str,
        priority: RequestPriority,
        use_riven_sub_bucket: bool,
    ) -> Result<Value, NetworkError> {
        let existing = {
            let mut map = self.single_flight.lock().await;
            if let Some((notify, slot)) = map.get(&key) {
                Some((Arc::clone(notify), Arc::clone(slot)))
            } else {
                let notify = Arc::new(Notify::new());
                let slot = Arc::new(Mutex::new(None));
                map.insert(key.clone(), (notify, slot));
                None
            }
        };

        if let Some((notify, slot)) = existing {
            notify.notified().await;
            let guard = slot.lock().await;
            return match guard.as_ref() {
                Some(Ok(v)) => Ok(v.clone()),
                Some(Err(msg)) => Err(NetworkError::Upstream {
                    status: 500,
                    message: msg.clone(),
                }),
                None => Err(NetworkError::Upstream {
                    status: 500,
                    message: "single-flight leader exited without result".into(),
                }),
            };
        }

        let res = self
            .execute_json(
                reqwest::Method::GET,
                path_and_query,
                priority,
                None,
                use_riven_sub_bucket,
                true,
            )
            .await;

        let entry = self.single_flight.lock().await.remove(&key);
        if let Some((notify, slot)) = entry {
            *slot.lock().await = Some(match &res {
                Ok(v) => Ok(v.clone()),
                Err(e) => Err(e.to_string()),
            });
            notify.notify_waiters();
        }
        res
    }

    /// Native WFM sign-in (`POST /v1/auth/signin`, `auth_type: header`, NEVER auto-retried).
    pub async fn sign_in(
        &self,
        email: &str,
        password: &str,
        device_id: &str,
    ) -> Result<WfmAuthSession, NetworkError> {
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "auth_type": "header",
            "device_id": device_id,
        });
        let resp = self
            .execute_json(
                reqwest::Method::POST,
                "/v1/auth/signin",
                RequestPriority::P0OverlayOrMutation,
                Some(body),
                false,
                false,
            )
            .await?;
        let slug = resp
            .pointer("/payload/user/ingame_name")
            .or_else(|| resp.pointer("/payload/user/slug"))
            .and_then(Value::as_str)
            .unwrap_or("tenno")
            .to_ascii_lowercase();
        let jwt = self.current_jwt().await.unwrap_or_default();
        let session = WfmAuthSession {
            jwt,
            market_slug: slug,
            device_id: device_id.to_owned(),
        };
        self.set_session(Some(session.clone())).await;
        Ok(session)
    }

    /// Fast primary valuation (`GET /v2/orders/item/{slug}/top` with `?rank=` / `?subtype=`).
    pub async fn fetch_top_orders(
        &self,
        variant: &MarketVariant,
        priority: RequestPriority,
    ) -> Result<PriceSnapshot, NetworkError> {
        let mut qs = Vec::new();
        if variant.mod_rank >= 0 {
            qs.push(format!("rank={}", variant.mod_rank));
        }
        if !variant.subtype.is_empty() {
            qs.push(format!("subtype={}", variant.subtype));
        }
        let path = if qs.is_empty() {
            format!("/v2/orders/item/{}/top", variant.market_slug.as_str())
        } else {
            format!(
                "/v2/orders/item/{}/top?{}",
                variant.market_slug.as_str(),
                qs.join("&")
            )
        };
        let json = self
            .single_flight_get(format!("top:{path}"), &path, priority, false)
            .await?;

        let parse_side = |side_key: &str| -> Vec<WfmOrderSummary> {
            json.pointer(&format!("/data/{side_key}"))
                .and_then(Value::as_array)
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(|o| {
                            Some(WfmOrderSummary {
                                order_id: o.get("id").and_then(Value::as_str)?.to_owned(),
                                seller_slug: o
                                    .pointer("/user/slug")
                                    .or_else(|| o.pointer("/user/ingameName"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("unknown")
                                    .to_ascii_lowercase(),
                                seller_status: o
                                    .pointer("/user/status")
                                    .and_then(Value::as_str)
                                    .unwrap_or("ingame")
                                    .to_owned(),
                                platinum: o.get("platinum").and_then(Value::as_i64)?,
                                quantity: o.get("quantity").and_then(Value::as_i64).unwrap_or(1),
                                per_trade: o.get("perTrade").and_then(Value::as_i64),
                                mod_rank: o.get("rank").and_then(Value::as_i64).map(|r| r as i32),
                                subtype: o
                                    .get("subtype")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned),
                            })
                        })
                        .collect()
                })
        };

        let top_sell = parse_side("sell");
        let top_buy = parse_side("buy");
        let live_min_sell = top_sell.iter().map(|o| o.platinum).min();
        let live_max_buy = top_buy.iter().map(|o| o.platinum).max();

        Ok(PriceSnapshot {
            variant: variant.clone(),
            top_sell,
            top_buy,
            live_min_sell,
            live_max_buy,
            wa_price_48h: None,
            median_48h: None,
            volume_48h: None,
            hydrated_at_ms: self.clock.now_ms() as i64,
            priority_tier: priority as i32,
        })
    }

    /// Fetch `/v1/items/{slug}/statistics` applying `10x`-median fake-close outlier rejection
    /// and returning daily `PriceHistoryDay` rows for permanent `user.db` accrual.
    pub async fn fetch_item_statistics(
        &self,
        variant: &MarketVariant,
    ) -> Result<Vec<PriceHistoryDay>, NetworkError> {
        let path = format!("/v1/items/{}/statistics", variant.market_slug.as_str());
        let json = self
            .single_flight_get(
                format!("stats:{path}"),
                &path,
                RequestPriority::P3OnDemand,
                false,
            )
            .await?;

        let raw_days = json
            .pointer("/payload/statistics_closed/90days")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut medians: Vec<f64> = raw_days
            .iter()
            .filter_map(|d| d.get("median").and_then(Value::as_f64))
            .filter(|v| *v > 0.0)
            .collect();
        medians.sort_by(f64::total_cmp);
        let global_median = if medians.is_empty() {
            None
        } else {
            Some(medians[medians.len() / 2])
        };

        let mut out = Vec::new();
        for d in raw_days {
            let Some(ts) = d.get("datetime").and_then(Value::as_str) else {
                continue;
            };
            let day_utc = ts.get(..10).unwrap_or(ts).to_owned();
            let wa = d.get("wa_price").and_then(Value::as_f64);
            let med = d.get("median").and_then(Value::as_f64);
            // Reject fake-close outliers exceeding `10x` median.
            if let (Some(gm), Some(day_med)) = (global_median, med)
                && day_med > gm * 10.0
            {
                continue;
            }
            out.push(PriceHistoryDay {
                variant: variant.clone(),
                day_utc,
                volume: d.get("volume").and_then(Value::as_i64).unwrap_or(0),
                min_price: d.get("min_price").and_then(Value::as_f64),
                max_price: d.get("max_price").and_then(Value::as_f64),
                open_price: d.get("open_price").and_then(Value::as_f64),
                closed_price: d.get("closed_price").and_then(Value::as_f64),
                avg_price: d.get("avg_price").and_then(Value::as_f64),
                wa_price: wa,
                median: med,
                donch_top: d.get("donch_top").and_then(Value::as_f64),
                donch_bot: d.get("donch_bot").and_then(Value::as_f64),
            });
        }
        Ok(out)
    }

    /// Fetch `GET /v2/orders/recent` (**Market Pulse**).
    pub async fn fetch_market_pulse(&self) -> Result<Value, NetworkError> {
        self.single_flight_get(
            "recent_pulse".to_owned(),
            "/v2/orders/recent",
            RequestPriority::P1VisibleViewport,
            false,
        )
        .await
    }

    /// Fetch active user orders (`GET /v2/orders/my`).
    pub async fn fetch_my_orders(&self) -> Result<Vec<MyMarketOrder>, NetworkError> {
        let json = self
            .execute_json(
                reqwest::Method::GET,
                "/v2/orders/my",
                RequestPriority::P0OverlayOrMutation,
                None,
                false,
                true,
            )
            .await?;
        let now_ms = self.clock.now_ms() as i64;
        let orders = json
            .get("data")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(|o| {
                        let slug_str = o
                            .pointer("/item/slug")
                            .or_else(|| o.get("slug"))
                            .and_then(Value::as_str)?;
                        let slug = MarketSlug::new(slug_str).ok()?;
                        let rank = o.get("rank").and_then(Value::as_i64).map(|r| r as i32);
                        let sub = o.get("subtype").and_then(Value::as_str);
                        Some(MyMarketOrder {
                            order_id: o.get("id").and_then(Value::as_str)?.to_owned(),
                            item_id: o
                                .get("itemId")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            variant: MarketVariant::new(slug, rank, sub),
                            order_type: o
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("sell")
                                .to_owned(),
                            platinum: o.get("platinum").and_then(Value::as_i64)?,
                            quantity: o.get("quantity").and_then(Value::as_i64).unwrap_or(1),
                            per_trade: o.get("perTrade").and_then(Value::as_i64),
                            amber_stars: o
                                .get("amberStars")
                                .and_then(Value::as_i64)
                                .map(|v| v as i32),
                            cyan_stars: o
                                .get("cyanStars")
                                .and_then(Value::as_i64)
                                .map(|v| v as i32),
                            visible: o.get("visible").and_then(Value::as_bool).unwrap_or(true),
                            synced_at_ms: now_ms,
                        })
                    })
                    .collect()
            });
        Ok(orders)
    }

    /// Close 1 trade on an active order (`POST /v2/order/{id}/close`).
    pub async fn close_order(&self, order_id: &str, quantity: i64) -> Result<(), NetworkError> {
        let _ = self
            .execute_json(
                reqwest::Method::POST,
                &format!("/v2/order/{order_id}/close"),
                RequestPriority::P0OverlayOrMutation,
                Some(serde_json::json!({ "quantity": quantity.max(1) })),
                false,
                false,
            )
            .await?;
        Ok(())
    }

    /// Search Riven auctions under the dedicated `12 req/min` (`burst 3`) sub-bucket + `10 min` cache
    /// (`max 50` keys), comma-joining `positive_stats` / `negative_stats`.
    pub async fn search_riven_auctions(
        &self,
        weapon_slug: &str,
        positive_stats: &[String],
        negative_stat: Option<&str>,
        sort_by: &str,
    ) -> Result<Value, NetworkError> {
        let mut qs = vec![
            "type=riven".to_owned(),
            format!("weapon_url_name={weapon_slug}"),
            format!("sort_by={sort_by}"),
        ];
        if !positive_stats.is_empty() {
            qs.push(format!("positive_stats={}", positive_stats.join(",")));
        }
        if let Some(neg) = negative_stat.filter(|s| !s.is_empty()) {
            qs.push(format!("negative_stats={neg}"));
        }
        let path = format!("/v1/auctions/search?{}", qs.join("&"));
        let now = self.clock.now_ms();

        {
            let cache = self.riven_cache.lock().await;
            if let Some(entry) = cache.get(&path)
                && now.saturating_sub(entry.stored_at_ms) < RIVEN_CACHE_TTL_MS
            {
                return Ok(entry.payload.clone());
            }
        }

        let payload = self
            .single_flight_get(
                format!("riven:{path}"),
                &path,
                RequestPriority::P1VisibleViewport,
                true,
            )
            .await?;

        let mut cache = self.riven_cache.lock().await;
        if cache.len() >= RIVEN_CACHE_MAX_KEYS
            && let Some(oldest_k) = cache
                .iter()
                .min_by_key(|(_, e)| e.stored_at_ms)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest_k);
        }
        cache.insert(
            path,
            RivenCacheEntry {
                stored_at_ms: now,
                payload: payload.clone(),
            },
        );
        Ok(payload)
    }

    /// Create a Riven contract explicitly serializing `buyout_price: null` for open-bid auctions
    /// (WFM v1 quirk encapsulation).
    pub async fn create_riven_contract(
        &self,
        weapon_slug: &str,
        starting_price: i64,
        buyout_price: Option<i64>,
        is_direct_sell: bool,
    ) -> Result<Value, NetworkError> {
        let body = serde_json::json!({
            "type": "riven",
            "weapon_url_name": weapon_slug,
            "starting_price": starting_price,
            "buyout_price": buyout_price,
            "is_direct_sell": is_direct_sell,
        });
        self.execute_json(
            reqwest::Method::POST,
            "/v1/auctions/create",
            RequestPriority::P0OverlayOrMutation,
            Some(body),
            false,
            false,
        )
        .await
    }

    /// Close/remove a Riven contract via `PUT /v1/auctions/entry/{id}/close`.
    pub async fn close_riven_contract(&self, contract_id: &str) -> Result<Value, NetworkError> {
        self.execute_json(
            reqwest::Method::PUT,
            &format!("/v1/auctions/entry/{contract_id}/close"),
            RequestPriority::P0OverlayOrMutation,
            Some(serde_json::json!({})),
            false,
            false,
        )
        .await
    }
}
