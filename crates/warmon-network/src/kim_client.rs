//! Direct standalone HTTP client for `kim.browse.wf` dialogue graphs and English localization.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::Client;
use warmon_domain::KimDialogueGraph;

use crate::{NetworkError, read_response_bounded};

/// Default upstream origin for Warframe 1999 / The Old Peace KIM dialogue data.
pub const KIM_DEFAULT_BASE_URL: &str = "https://kim.browse.wf";
/// Upper bound on a single KIM JSON payload (16 MiB covers `en.json` comfortably).
pub const MAX_KIM_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// Default client cache TTL for KIM dialogue graphs & dictionary (7 days).
pub const KIM_CACHE_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone)]
pub struct KimEndpoints {
    pub base_url: String,
}

impl Default for KimEndpoints {
    fn default() -> Self {
        Self {
            base_url: KIM_DEFAULT_BASE_URL.to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct KimClient {
    http: Client,
    endpoints: KimEndpoints,
}

impl Default for KimClient {
    fn default() -> Self {
        Self::new(KimEndpoints::default())
    }
}

impl KimClient {
    pub fn new(endpoints: KimEndpoints) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("WarMon/0.1 (Warframe Companion)")
            .build()
            .unwrap_or_else(|_| Client::new());
        Self { http, endpoints }
    }

    pub fn endpoints(&self) -> &KimEndpoints {
        &self.endpoints
    }

    /// Fetch raw `dicts/en.json` bytes from `kim.browse.wf` and validate JSON structure off the async runtime.
    pub async fn fetch_en_dict_raw(
        &self,
    ) -> Result<(Vec<u8>, HashMap<String, String>), NetworkError> {
        let url = format!(
            "{}/dicts/en.json",
            self.endpoints.base_url.trim_end_matches('/')
        );
        let bytes = self.fetch_bounded(&url).await?;
        let parsed = tokio::task::spawn_blocking(move || {
            let dict: HashMap<String, String> = serde_json::from_slice(&bytes)?;
            Ok::<_, serde_json::Error>((bytes, dict))
        })
        .await
        .map_err(|e| NetworkError::Upstream {
            status: 500,
            message: format!("KIM dict parse task failed: {e}"),
        })??;
        Ok(parsed)
    }

    /// Fetch raw `data/{file_stem}Dialogue_rom.dialogue.json` bytes and parse into a `KimDialogueGraph`.
    pub async fn fetch_dialogue_graph_raw(
        &self,
        file_stem: &str,
    ) -> Result<(Vec<u8>, KimDialogueGraph), NetworkError> {
        let clean: String = file_stem
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        if clean.is_empty() {
            return Err(NetworkError::Upstream {
                status: 400,
                message: "empty KIM dialogue file stem".to_owned(),
            });
        }
        let url = format!(
            "{}/data/{clean}Dialogue_rom.dialogue.json",
            self.endpoints.base_url.trim_end_matches('/')
        );
        let bytes = self.fetch_bounded(&url).await?;
        let parsed = tokio::task::spawn_blocking(move || {
            let graph = KimDialogueGraph::parse(clean, &bytes)?;
            Ok::<_, serde_json::Error>((bytes, graph))
        })
        .await
        .map_err(|e| NetworkError::Upstream {
            status: 500,
            message: format!("KIM graph parse task failed: {e}"),
        })??;
        Ok(parsed)
    }

    async fn fetch_bounded(&self, url: &str) -> Result<Vec<u8>, NetworkError> {
        let resp = self.http.get(url).send().await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(NetworkError::Upstream {
                status: status.as_u16(),
                message: format!("KIM upstream returned {status}"),
            });
        }
        read_response_bounded(resp, MAX_KIM_PAYLOAD_BYTES, "KIM payload").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn fetches_and_parses_kim_dict_and_graph_from_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let Ok(n) = stream.read(&mut buf).await else {
                    continue;
                };
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let body = match path {
                    "/dicts/en.json" => br#"{"tag1":"Hello Drifter"}"#.to_vec(),
                    "/data/KayaDialogue_rom.dialogue.json" => {
                        br#"[{"type":"/EE/Types/Engine/StartDialogueNode","Id":0,"Content":"KayaRank1Convo1","Outgoing":[1]},{"type":"/EE/Types/Engine/EndDialogueNode","Id":1}]"#.to_vec()
                    }
                    _ => b"{}".to_vec(),
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(hdr.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });

        let client = KimClient::new(KimEndpoints {
            base_url: format!("http://{addr}"),
        });
        let (_, dict) = client.fetch_en_dict_raw().await.expect("dict");
        assert_eq!(dict.get("tag1").map(String::as_str), Some("Hello Drifter"));

        let (_, graph) = client
            .fetch_dialogue_graph_raw("Kaya")
            .await
            .expect("graph");
        assert_eq!(graph.start_node_for("KayaRank1Convo1"), Some(0));

        server.abort();
    }
}
