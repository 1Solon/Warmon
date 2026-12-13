//! DNS-pinned, zero-redirect SSRF-safe `WebhookClient` (`M5.2`, `07-notifications-and-webhooks.md`):
//! - Strict HTTPS-only (except explicit test override) + full IPv4/IPv6 private/loopback/link-local/
//!   CGNAT/multicast/IPv4-mapped-IPv6 (`::ffff:127.0.0.1`, `::ffff:169.254.169.254`) rejection
//! - Resolves DNS ONCE, validates EVERY returned IP, and pins validated `SocketAddr`s via
//!   `reqwest::ClientBuilder::resolve_to_addrs` to defeat TOCTOU DNS rebinding
//! - `reqwest::redirect::Policy::none()` (zero automatic redirects)
//! - Discord `allowed_mentions` lock (`parse: []`, optional single `users: [id]`, NEVER `@everyone`/`@here`)
//! - Max `5` webhook targets, `32`-item bounded queue, `5`-strike circuit breaker (`paused_invalid_endpoint`).

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::NetworkError;
use crate::catalog_sync::WARMON_USER_AGENT;

pub const MAX_WEBHOOK_TARGETS: usize = 5;
pub const MAX_WEBHOOK_QUEUE_LEN: usize = 32;
pub const WEBHOOK_CIRCUIT_BREAKER_STRIKES: u32 = 5;

/// Returns `true` if `ip` is globally routable (strictly rejecting loopback, private RFC1918,
/// link-local `169.254.0.0/16`, CGNAT `100.64.0.0/10`, multicast, unspecified, documentation,
/// ULA `fc00::/7`, IPv6 link-local `fe80::/10`, and IPv4-mapped IPv6 `::ffff:0:0/96` wrapping any bad IPv4).
pub fn is_public_unicast_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ipv4(mapped);
            }
            is_public_ipv6(v6)
        }
    }
}

fn is_public_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    let is_cgnat = o[0] == 100 && (o[1] & 0b1100_0000) == 64; // 100.64.0.0/10
    let is_benchmark = o[0] == 198 && (o[1] == 18 || o[1] == 19); // 198.18.0.0/15
    let is_doc = (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113);
    let is_reserved = o[0] >= 240 || o[0] == 0;
    !(v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_unspecified()
        || is_cgnat
        || is_benchmark
        || is_doc
        || is_reserved)
}

fn is_public_ipv6(v6: Ipv6Addr) -> bool {
    let seg0 = v6.segments()[0];
    let is_ula = (seg0 & 0xfe00) == 0xfc00; // fc00::/7
    let is_link_local = (seg0 & 0xffc0) == 0xfe80; // fe80::/10
    let is_site_local = (seg0 & 0xffc0) == 0xfec0; // fec0::/10
    !(v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || is_ula
        || is_link_local
        || is_site_local)
}

/// Validate webhook URL scheme (`https://` only), host, and literal IP rules before DNS resolution.
pub fn validate_webhook_url_syntax(raw_url: &str) -> Result<(Url, String, u16), NetworkError> {
    let parsed = Url::parse(raw_url)?;
    if parsed.scheme() != "https" {
        return Err(NetworkError::SsrfRejected(
            "webhook URL must use https://".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(NetworkError::SsrfRejected(
            "userinfo credentials in webhook URL are forbidden".into(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| NetworkError::SsrfRejected("missing host".into()))?
        .to_owned();
    let lower_host = host.to_ascii_lowercase();
    if lower_host == "localhost"
        || lower_host
            .rsplit('.')
            .next()
            .is_some_and(|tld| matches!(tld, "localhost" | "local" | "internal"))
    {
        return Err(NetworkError::SsrfRejected(format!(
            "local/internal hostname rejected: {host}"
        )));
    }
    // Check literal IPv4 / IPv6 hosts immediately (handling bracketed IPv6).
    let stripped = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = stripped.parse::<IpAddr>()
        && !is_public_unicast_ip(ip)
    {
        return Err(NetworkError::SsrfRejected(format!(
            "non-public IP literal rejected: {ip}"
        )));
    }
    let port = parsed.port_or_known_default().unwrap_or(443);
    Ok((parsed, host, port))
}

/// Validate every resolved address from DNS and return pinned `SocketAddr`s.
pub fn validate_resolved_addrs(addrs: &[SocketAddr]) -> Result<Vec<SocketAddr>, NetworkError> {
    if addrs.is_empty() {
        return Err(NetworkError::SsrfRejected(
            "DNS returned zero addresses".into(),
        ));
    }
    for addr in addrs {
        if !is_public_unicast_ip(addr.ip()) {
            return Err(NetworkError::SsrfRejected(format!(
                "DNS resolved to non-public IP: {}",
                addr.ip()
            )));
        }
    }
    Ok(addrs.to_vec())
}

/// Sanitize a Discord webhook payload, neutralizing `@everyone`/`@here` and locking `allowed_mentions`.
pub fn build_safe_discord_payload(title: &str, body: &str, mention_user_id: Option<&str>) -> Value {
    let safe_title = neutralize_mass_mentions(title);
    let safe_body = neutralize_mass_mentions(body);
    let mut allowed_users: Vec<String> = Vec::new();
    let mut content = String::new();
    if let Some(uid) = mention_user_id
        && !uid.is_empty()
        && uid.chars().all(|c| c.is_ascii_digit())
    {
        allowed_users.push(uid.to_owned());
        content = format!("<@{uid}> ");
    }
    let _ = write!(content, "**{safe_title}** — {safe_body}");

    serde_json::json!({
        "content": content,
        "allowed_mentions": {
            "parse": [],
            "users": allowed_users
        }
    })
}

fn neutralize_mass_mentions(s: &str) -> String {
    s.replace("@everyone", "@\u{200b}everyone")
        .replace("@here", "@\u{200b}here")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedWebhookItem {
    pub target_id: String,
    pub payload: Value,
}

#[derive(Debug, Default)]
struct BreakerState {
    strikes: HashMap<String, u32>,
    paused: HashMap<String, bool>,
    queue: VecDeque<QueuedWebhookItem>,
}

/// Bounded-queue, 5-strike circuit-breaker, DNS-pinned SSRF-safe webhook dispatcher.
#[derive(Clone, Default)]
pub struct WebhookClient {
    state: Arc<Mutex<BreakerState>>,
}

impl WebhookClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&self, item: QueuedWebhookItem) -> usize {
        let Ok(mut st) = self.state.lock() else {
            return 0;
        };
        if st.paused.get(&item.target_id).copied().unwrap_or(false) {
            return st.queue.len();
        }
        if st.queue.len() >= MAX_WEBHOOK_QUEUE_LEN {
            st.queue.pop_front();
        }
        st.queue.push_back(item);
        st.queue.len()
    }

    pub fn queue_depth(&self) -> usize {
        self.state.lock().map_or(0, |st| st.queue.len())
    }

    pub fn is_paused(&self, target_id: &str) -> bool {
        self.state
            .lock()
            .ok()
            .and_then(|st| st.paused.get(target_id).copied())
            .unwrap_or(false)
    }

    pub fn record_failure(&self, target_id: &str) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        let count = st.strikes.entry(target_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        if *count >= WEBHOOK_CIRCUIT_BREAKER_STRIKES {
            st.paused.insert(target_id.to_owned(), true);
            return true;
        }
        false
    }

    pub fn record_success(&self, target_id: &str) {
        if let Ok(mut st) = self.state.lock() {
            st.strikes.insert(target_id.to_owned(), 0);
        }
    }

    /// Resolve DNS once, verify all returned IPs against SSRF rules, and dispatch via a pinned
    /// zero-redirect `reqwest::Client`.
    pub async fn post_pinned_ssrf_safe(
        &self,
        target_id: &str,
        raw_url: &str,
        payload: &Value,
    ) -> Result<u16, NetworkError> {
        if self.is_paused(target_id) {
            return Err(NetworkError::SsrfRejected(
                "webhook target paused after 5 consecutive failures".into(),
            ));
        }
        let (parsed, host, port) = validate_webhook_url_syntax(raw_url)?;
        let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|e| NetworkError::SsrfRejected(format!("DNS lookup failed: {e}")))?
            .collect();
        let pinned = validate_resolved_addrs(&resolved)?;
        self.post_to_pinned_addrs(target_id, &parsed, &host, &pinned, payload)
            .await
    }

    /// Execute a zero-redirect POST pinned directly to pre-validated `SocketAddr`s (also used in
    /// local mock tests to verify `Policy::none()` redirect rejection).
    pub async fn post_to_pinned_addrs(
        &self,
        target_id: &str,
        url: &Url,
        host: &str,
        pinned: &[SocketAddr],
        payload: &Value,
    ) -> Result<u16, NetworkError> {
        let client = reqwest::Client::builder()
            .user_agent(WARMON_USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, pinned)
            .timeout(Duration::from_secs(10))
            .build()?;
        let resp = client.post(url.clone()).json(payload).send().await?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            let _ = self.record_failure(target_id);
            return Err(NetworkError::SsrfRejected(format!(
                "redirect status {status} rejected by zero-redirect policy"
            )));
        }
        if (200..300).contains(&status) {
            self.record_success(target_id);
            Ok(status)
        } else {
            let _ = self.record_failure(target_id);
            Err(NetworkError::Upstream {
                status,
                message: "webhook returned non-2xx".into(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adversarial_ssrf_matrix_rejects_private_loopback_cgnat_link_local_and_ipv4_mapped_ipv6() {
        let blocked = [
            "http://discord.com/api/webhooks/1/a",
            "https://localhost/hook",
            "https://foo.localhost/hook",
            "https://127.0.0.1/hook",
            "https://10.0.0.1/hook",
            "https://172.16.0.1/hook",
            "https://192.168.1.1/hook",
            "https://169.254.169.254/latest/meta-data/",
            "https://100.64.0.1/hook",
            "https://[::1]/hook",
            "https://[fe80::1]/hook",
            "https://[fc00::1]/hook",
            "https://[::ffff:127.0.0.1]/hook",
            "https://[::ffff:169.254.169.254]/hook",
            "https://user:pass@discord.com/api/webhooks/1/a",
        ];
        for url in blocked {
            assert!(
                validate_webhook_url_syntax(url).is_err(),
                "SSRF URL MUST be rejected: {url}"
            );
        }

        // Legitimate public HTTPS endpoint passes syntax check.
        assert!(validate_webhook_url_syntax("https://discord.com/api/webhooks/1/token").is_ok());

        // DNS rebinding TOCTOU: if ANY returned IP is private/loopback/IPv4-mapped, reject whole set!
        let mixed_dns = vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(162, 159, 135, 232)), 443),
            SocketAddr::new(IpAddr::V6("::ffff:127.0.0.1".parse().expect("v6")), 443),
        ];
        assert!(validate_resolved_addrs(&mixed_dns).is_err());

        let clean_dns = vec![SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(162, 159, 135, 232)),
            443,
        )];
        assert!(validate_resolved_addrs(&clean_dns).is_ok());
    }

    #[test]
    fn discord_payload_locks_allowed_mentions_and_neutralizes_everyone_here() {
        let p = build_safe_discord_payload(
            "@everyone Alert",
            "Ping @here now",
            Some("123456789012345678"),
        );
        let content = p["content"].as_str().expect("content");
        assert!(!content.contains("@everyone"));
        assert!(!content.contains("@here"));
        assert!(content.starts_with("<@123456789012345678> "));
        assert_eq!(p["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(
            p["allowed_mentions"]["users"],
            serde_json::json!(["123456789012345678"])
        );
    }

    #[test]
    fn webhook_queue_bounds_and_five_strike_circuit_breaker_work() {
        let client = WebhookClient::new();
        for i in 0..40 {
            client.enqueue(QueuedWebhookItem {
                target_id: "t1".into(),
                payload: serde_json::json!({"i": i}),
            });
        }
        assert_eq!(client.queue_depth(), MAX_WEBHOOK_QUEUE_LEN);

        for _ in 0..4 {
            assert!(!client.record_failure("t1"));
        }
        assert!(client.record_failure("t1"), "5th strike must trip breaker");
        assert!(client.is_paused("t1"));
    }
}
