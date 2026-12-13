//! Single persistent `warframe.market` WebSocket client (`WfmSocket`, `ADR-0004`):
//! - `Sec-WebSocket-Protocol: wfm`, `Origin: https://warframe.market`, `1 MiB` max payload
//! - `30 s` Ping, `1s -> 60s` exponential backoff reset ONLY after `60 s` stable auth
//! - Hard stop to logged-out after `3` consecutive `auth/signIn:error` rejections
//! - Multiplexes `@wfm|cmd/status/set` (Presence Hold), incoming DMs, and order invalidations

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{
    Message, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig,
};
use warmon_domain::{PresenceHold, WfmStatus};

pub const WFM_WS_URL: &str = "wss://ws.warframe.market/socket";
pub const WFM_WS_MAX_PAYLOAD: usize = 1024 * 1024;
pub const WFM_WS_PING_INTERVAL_SECS: u64 = 30;
pub const WFM_WS_STABLE_AUTH_RESET_SECS: u64 = 60;
pub const WFM_WS_MAX_AUTH_STRIKES: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WfmSocketEvent {
    Connected,
    AuthSucceeded,
    AuthHardStopped { consecutive_errors: u32 },
    PresenceUpdated(PresenceHold),
    DirectMessage { sender: String, body: String },
    OrdersInvalidated,
    Disconnected { reason: String },
}

/// Build the `@wfm|cmd/status/set` Presence Hold payload.
pub fn encode_status_set_cmd(status: WfmStatus, duration_secs: Option<u64>) -> String {
    let status_str = match status {
        WfmStatus::Ingame => "ingame",
        WfmStatus::Online => "online",
        WfmStatus::Invisible => "invisible",
    };
    let payload = match duration_secs {
        Some(dur) => serde_json::json!({
            "route": "@wfm|cmd/status/set",
            "payload": { "status": status_str, "duration": dur }
        }),
        None => serde_json::json!({
            "route": "@wfm|cmd/status/set",
            "payload": { "status": status_str }
        }),
    };
    payload.to_string()
}

/// Build the `@wfm|cmd/auth/signIn` command.
pub fn encode_auth_signin_cmd(jwt: &str) -> String {
    serde_json::json!({
        "route": "@wfm|cmd/auth/signIn",
        "payload": { "token": jwt }
    })
    .to_string()
}

/// Exponential backoff state machine: `1s -> 60s`, reset ONLY after `60s` stable auth,
/// hard-stopping after `3` consecutive `auth/signIn:error` strikes.
#[derive(Debug, Clone, Default)]
pub struct WfmSocketBackoff {
    pub attempt: u32,
    pub consecutive_auth_errors: u32,
}

impl WfmSocketBackoff {
    pub fn next_delay_secs(&mut self) -> u64 {
        let delay = 1u64.checked_shl(self.attempt.min(6)).unwrap_or(60).min(60);
        self.attempt = self.attempt.saturating_add(1);
        delay
    }

    pub fn record_stable_session(&mut self, uptime_secs: u64) {
        if uptime_secs >= WFM_WS_STABLE_AUTH_RESET_SECS {
            self.attempt = 0;
        }
    }

    /// Returns `true` when the 3-strike auth hard-stop has been reached.
    pub fn record_auth_error(&mut self) -> bool {
        self.consecutive_auth_errors = self.consecutive_auth_errors.saturating_add(1);
        self.consecutive_auth_errors >= WFM_WS_MAX_AUTH_STRIKES
    }

    pub fn record_auth_ok(&mut self) {
        self.consecutive_auth_errors = 0;
    }
}

/// Parse an inbound WFM WebSocket JSON text frame into a typed `WfmSocketEvent`.
pub fn parse_wfm_socket_frame(raw: &str) -> Option<WfmSocketEvent> {
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let route = val.get("route").and_then(serde_json::Value::as_str)?;
    match route {
        "@wfm|cmd/auth/signIn:ok" => Some(WfmSocketEvent::AuthSucceeded),
        "@wfm|cmd/auth/signIn:error" => Some(WfmSocketEvent::AuthHardStopped {
            consecutive_errors: 1,
        }),
        "@wfm|cmd/status/set:ok" | "@wfm|event/status/set" => {
            let status_str = val
                .pointer("/payload/status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("invisible");
            let status = match status_str {
                "ingame" => WfmStatus::Ingame,
                "online" => WfmStatus::Online,
                _ => WfmStatus::Invisible,
            };
            let expires_at_ms = val
                .pointer("/payload/statusUntil")
                .and_then(serde_json::Value::as_i64);
            Some(WfmSocketEvent::PresenceUpdated(PresenceHold {
                status,
                expires_at_ms,
            }))
        }
        "@wfm|event/messages/new" => {
            let sender = val
                .pointer("/payload/sender")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let body = val
                .pointer("/payload/message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            Some(WfmSocketEvent::DirectMessage { sender, body })
        }
        r if r.contains("orders/") || r.contains("auctions/") => {
            Some(WfmSocketEvent::OrdersInvalidated)
        }
        _ => None,
    }
}

/// Run a single authenticated WFM WebSocket session over `ws_url` until close or auth hard-stop.
pub async fn run_wfm_socket_once(
    ws_url: &str,
    jwt: &str,
    mut outbound_rx: mpsc::Receiver<String>,
    events_tx: mpsc::Sender<WfmSocketEvent>,
    backoff: &mut WfmSocketBackoff,
) -> Result<(), String> {
    let mut req = ws_url.into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("wfm"));
    req.headers_mut().insert(
        "Origin",
        HeaderValue::from_static("https://warframe.market"),
    );

    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(WFM_WS_MAX_PAYLOAD);
    cfg.max_frame_size = Some(WFM_WS_MAX_PAYLOAD);

    let (ws_stream, _) = tokio_tungstenite::connect_async_with_config(req, Some(cfg), false)
        .await
        .map_err(|e| e.to_string())?;
    let _ = events_tx.send(WfmSocketEvent::Connected).await;

    let (mut write, mut read) = ws_stream.split();
    write
        .send(Message::Text(encode_auth_signin_cmd(jwt).into()))
        .await
        .map_err(|e| e.to_string())?;

    let mut ping_interval = tokio::time::interval(Duration::from_secs(WFM_WS_PING_INTERVAL_SECS));
    ping_interval.tick().await; // consume immediate tick

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                if write.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            Some(cmd_json) = outbound_rx.recv() => {
                if write.send(Message::Text(cmd_json.into())).await.is_err() {
                    break;
                }
            }
            maybe_msg = read.next() => {
                let Some(msg_res) = maybe_msg else { break };
                let Ok(msg) = msg_res else { break };
                if let Message::Text(txt) = msg
                    && let Some(ev) = parse_wfm_socket_frame(&txt)
                {
                    match ev {
                        WfmSocketEvent::AuthSucceeded => {
                            backoff.record_auth_ok();
                            let _ = events_tx.send(WfmSocketEvent::AuthSucceeded).await;
                        }
                        WfmSocketEvent::AuthHardStopped { .. } => {
                            let hard_stop = backoff.record_auth_error();
                            let _ = events_tx.send(WfmSocketEvent::AuthHardStopped {
                                consecutive_errors: backoff.consecutive_auth_errors,
                            }).await;
                            if hard_stop {
                                return Err("3 consecutive auth/signIn:error rejections".into());
                            }
                            break;
                        }
                        other => {
                            let _ = events_tx.send(other).await;
                        }
                    }
                }
            }
        }
    }

    let _ = events_tx
        .send(WfmSocketEvent::Disconnected {
            reason: "closed".into(),
        })
        .await;
    Ok(())
}
