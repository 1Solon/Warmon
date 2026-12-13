//! `WarframeApiClient`: DE `inventory.php` (primary + `mobile.warframe.com` fallback, 16 MiB cap,
//! polling/backoff) and public `getProfileViewingData.php` (no nonce, 60 s minimum interval, 40 MiB cap).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::header::ACCEPT;

use crate::{Clock, NetworkError, SystemClock};

pub const MAX_INVENTORY_HTTP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PROFILE_HTTP_BYTES: usize = 40 * 1024 * 1024;
pub const PROFILE_MIN_INTERVAL_MS: u64 = 60_000;

#[derive(Debug, Clone)]
pub struct WarframeApiEndpoints {
    pub primary_inventory_url: String,
    pub fallback_inventory_url: String,
    pub profile_viewing_url: String,
}

impl Default for WarframeApiEndpoints {
    fn default() -> Self {
        Self {
            primary_inventory_url: "https://api.warframe.com/api/inventory.php".to_owned(),
            fallback_inventory_url: "https://mobile.warframe.com/api/inventory.php".to_owned(),
            profile_viewing_url: "https://api.warframe.com/cdn/getProfileViewingData.php"
                .to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryPollFailure {
    LocalTransient,
    LoggedInScanMiss,
    HttpBackoff {
        consecutive_failures: u32,
        retry_after_ms: Option<u64>,
    },
}

/// Compute next inventory poll delay per `04-inventory-and-telemetry.md §1`.
pub fn inventory_poll_backoff_ms(failure: Option<InventoryPollFailure>) -> u64 {
    const TEN_MIN: u64 = 10 * 60 * 1_000;
    const NINETY_SEC: u64 = 90 * 1_000;
    const TWENTY_MIN: u64 = 20 * 60 * 1_000;
    const THIRTY_MIN: u64 = 30 * 60 * 1_000;

    match failure {
        None | Some(InventoryPollFailure::LoggedInScanMiss) => TEN_MIN,
        Some(InventoryPollFailure::LocalTransient) => NINETY_SEC,
        Some(InventoryPollFailure::HttpBackoff {
            consecutive_failures,
            retry_after_ms,
        }) => {
            let exp = match consecutive_failures {
                0 | 1 => TEN_MIN,
                2 => TWENTY_MIN,
                _ => THIRTY_MIN,
            };
            retry_after_ms.map_or(exp, |ra| ra.max(exp).min(THIRTY_MIN))
        }
    }
}

#[derive(Clone)]
pub struct WarframeApiClient {
    http: reqwest::Client,
    endpoints: WarframeApiEndpoints,
    clock: Arc<dyn Clock>,
    last_profile_fetch_ms: Arc<Mutex<Option<u64>>>,
}

impl WarframeApiClient {
    pub fn new(
        endpoints: WarframeApiEndpoints,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, NetworkError> {
        let http = reqwest::Client::builder()
            .user_agent("Mozilla/5.0")
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            endpoints,
            clock,
            last_profile_fetch_ms: Arc::new(Mutex::new(None)),
        })
    }

    pub fn with_defaults() -> Result<Self, NetworkError> {
        Self::new(WarframeApiEndpoints::default(), Arc::new(SystemClock))
    }

    /// Fetch raw `inventory.php` JSON using primary `api.warframe.com` with `mobile.warframe.com` fallback.
    pub async fn fetch_inventory(
        &self,
        account_id: &str,
        nonce: &str,
    ) -> Result<Vec<u8>, NetworkError> {
        for base in [
            &self.endpoints.primary_inventory_url,
            &self.endpoints.fallback_inventory_url,
        ] {
            let url = format!("{base}?accountId={account_id}&nonce={nonce}");
            let resp = self
                .http
                .get(&url)
                .header(ACCEPT, "application/json,*/*")
                .send()
                .await;
            let Ok(resp) = resp else {
                continue;
            };
            let status = resp.status().as_u16();
            if status == 401 || status == 403 {
                return Err(NetworkError::Upstream {
                    status,
                    message: "DE inventory.php rejected session nonce".to_owned(),
                });
            }
            if status == 429 {
                let ra = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .map_or(30_000, |s| s * 1_000);
                return Err(NetworkError::RateLimited { retry_after_ms: ra });
            }
            if !resp.status().is_success() {
                continue;
            }
            let bytes = resp.bytes().await?;
            if bytes.len() > MAX_INVENTORY_HTTP_BYTES {
                return Err(NetworkError::Upstream {
                    status: 200,
                    message: "DE inventory.php response exceeded 16 MiB cap".to_owned(),
                });
            }
            return Ok(bytes.to_vec());
        }
        Err(NetworkError::Upstream {
            status: 503,
            message: "DE inventory.php unavailable on primary and mobile fallback".to_owned(),
        })
    }

    /// Fetch public `getProfileViewingData.php?playerId=<24-hex>` enforcing the 60 s client interval.
    pub async fn fetch_profile_viewing_data(
        &self,
        account_id: &str,
    ) -> Result<Vec<u8>, NetworkError> {
        let now = self.clock.now_ms();
        {
            let guard = self.last_profile_fetch_ms.lock().ok();
            if let Some(Some(prev)) = guard.as_deref()
                && now.saturating_sub(*prev) < PROFILE_MIN_INTERVAL_MS
            {
                return Err(NetworkError::RateLimited {
                    retry_after_ms: PROFILE_MIN_INTERVAL_MS - now.saturating_sub(*prev),
                });
            }
        }

        let url = format!(
            "{}?playerId={account_id}",
            self.endpoints.profile_viewing_url
        );
        let resp = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(20))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(NetworkError::Upstream {
                status: resp.status().as_u16(),
                message: "DE getProfileViewingData.php failed".to_owned(),
            });
        }
        let bytes = resp.bytes().await?;
        if bytes.len() > MAX_PROFILE_HTTP_BYTES {
            return Err(NetworkError::Upstream {
                status: 200,
                message: "DE profile response exceeded 40 MiB cap".to_owned(),
            });
        }
        if let Ok(mut guard) = self.last_profile_fetch_ms.lock() {
            *guard = Some(now);
        }
        Ok(bytes.to_vec())
    }
}
