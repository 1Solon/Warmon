//! Standalone direct upstream sync, World State, `warframe.market` v2/v1 + WebSocket,
//! Warframe API, and SSRF-safe webhook clients.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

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

    #[test]
    fn fake_clock_advances_deterministically() {
        let clock = FakeClock::new(1_000);
        assert_eq!(clock.now_ms(), 1_000);
        assert_eq!(clock.advance(500), 1_500);
        assert_eq!(clock.now_ms(), 1_500);
    }
}
