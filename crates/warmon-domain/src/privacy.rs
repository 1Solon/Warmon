//! Always-on privacy and secret scrubber for logs, diagnostics, and exports.

/// Redacts sensitive tokens, credentials, webhook URLs, OS user home paths, and known IGNs.
#[derive(Debug, Clone, Default)]
pub struct PrivacyScrubber {
    known_igns: Vec<String>,
    os_user_paths: Vec<String>,
}

impl PrivacyScrubber {
    pub fn new(known_igns: Vec<String>, os_user_paths: Vec<String>) -> Self {
        Self {
            known_igns: known_igns.into_iter().filter(|s| !s.is_empty()).collect(),
            os_user_paths: os_user_paths
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    /// Scrub all sensitive tokens, headers, webhook URLs, user paths, and known IGNs.
    pub fn scrub(&self, input: &str) -> String {
        let mut out = input.to_owned();

        // 1. Redact explicit OS user paths (raw, escaped-backslash, forward-slash, and URL-encoded variants).
        for path in &self.os_user_paths {
            let escaped = path.replace('\\', "\\\\");
            let slash = path.replace('\\', "/");
            let encoded = percent_encode_path(&slash);
            for variant in [
                escaped.as_str(),
                path.as_str(),
                slash.as_str(),
                encoded.as_str(),
            ] {
                if !variant.is_empty() {
                    out = out.replace(variant, "<USER_DIR>");
                }
            }
        }

        // 2. Redact Windows / Linux home paths generically (`C:\Users\<name>`, `C:\\Users\\<name>`, `/home/<name>`).
        out = redact_generic_home_paths(&out);

        // 3. Redact DE query parameters (`accountId=...`, `nonce=...`, `playerId=...`).
        for key in ["accountId=", "nonce=", "playerId=", "cf_clearance="] {
            out = redact_key_value(&out, key, "[REDACTED]");
        }

        // 3b. Redact structured TOML/JSON sensitive fields case-insensitively (`AccountId`, `manual_account_id`, etc.).
        for field in [
            "manual_account_id",
            "account_id",
            "accountid",
            "nonce",
            "player_id",
            "playerid",
            "cf_clearance",
            "access_token",
            "refresh_token",
            "auth_token",
            "webhook_url",
        ] {
            out = redact_structured_field(&out, field, "[REDACTED]");
        }

        // 4. Redact Bearer / JWT tokens (`eyJ...` three-part base64url).
        out = redact_jwts(&out);

        // 5. Redact Authorization / Cookie / X-CSRFToken header values.
        for header in [
            "Authorization:",
            "authorization:",
            "Cookie:",
            "cookie:",
            "X-CSRFToken:",
        ] {
            out = redact_header_line(&out, header);
        }

        // 6. Redact Discord and generic webhook URLs.
        out = redact_webhook_urls(&out);

        // 7. Redact known player IGNs.
        for ign in &self.known_igns {
            out = out.replace(ign, "<PLAYER>");
        }

        out
    }

    /// Structurally parse and recursively redact a JSON document (preserving valid JSON output even
    /// for nested objects such as `{"accountId":{"$oid":"..."}}` or numeric nonces), falling back
    /// to text scrubbing if the payload is not valid JSON.
    pub fn scrub_json(&self, input: &str) -> String {
        match serde_json::from_str::<serde_json::Value>(input) {
            Ok(mut val) => {
                self.scrub_json_value(&mut val);
                serde_json::to_string_pretty(&val).unwrap_or_else(|_| self.scrub(input))
            }
            Err(_) => self.scrub(input),
        }
    }

    fn scrub_json_value(&self, val: &mut serde_json::Value) {
        match val {
            serde_json::Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    if is_sensitive_key_name(k) {
                        *v = serde_json::Value::String("[REDACTED]".to_owned());
                    } else {
                        self.scrub_json_value(v);
                    }
                }
            }
            serde_json::Value::Array(arr) => {
                for item in arr.iter_mut() {
                    self.scrub_json_value(item);
                }
            }
            serde_json::Value::String(s) => {
                *s = self.scrub(s);
            }
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
        }
    }
}

fn is_sensitive_key_name(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "accountid"
            | "manualaccountid"
            | "playerid"
            | "nonce"
            | "cfclearance"
            | "accesstoken"
            | "refreshtoken"
            | "authtoken"
            | "webhookurl"
            | "authorization"
            | "cookie"
            | "xcsrftoken"
    )
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            other => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

fn redact_generic_home_paths(input: &str) -> String {
    let mut result = input.to_owned();
    for prefix in [
        "C:\\\\Users\\\\",
        "C:\\Users\\",
        "C:/Users/",
        "/home/",
        "/Users/",
    ] {
        let mut cursor = 0;
        while let Some(rel_idx) = result[cursor..].find(prefix) {
            let start = cursor + rel_idx;
            let user_start = start + prefix.len();
            let user_end = result[user_start..]
                .find(['\\', '/', ' ', '"', '\'', '\n', '\r', '&', '?', ')'])
                .map_or(result.len(), |offset| user_start + offset);
            if user_end > user_start {
                result.replace_range(start..user_end, "<USER_HOME>");
                cursor = start + "<USER_HOME>".len();
            } else {
                cursor = user_start;
            }
        }
    }
    result
}

/// Redact TOML (`key = "val"` / `key = 'val'`) and JSON (`"key": "val"`) assignments for sensitive
/// fields case-insensitively, tolerating multiline whitespace around `=` / `:` and nested `{...}`.
fn redact_structured_field(input: &str, field_lower: &str, replacement: &str) -> String {
    let mut result = input.to_owned();
    let mut cursor = 0;
    while cursor < result.len() {
        let lower_tail = result[cursor..].to_ascii_lowercase();
        let Some(rel_idx) = lower_tail.find(field_lower) else {
            break;
        };
        let start = cursor + rel_idx;
        let before_ok = start == 0
            || !result[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let after_key = start + field_lower.len();
        let after_key_ok = after_key >= result.len()
            || !result[after_key..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !before_ok || !after_key_ok {
            cursor = after_key;
            continue;
        }
        let mut idx = after_key;
        let bytes = result.as_bytes();
        // Optional closing quote for JSON keys (`"field": ...`)
        if idx < bytes.len() && (bytes[idx] == b'"' || bytes[idx] == b'\'') {
            idx += 1;
        }
        // Skip whitespace (including multiline assignments)
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        // Expect `=` (TOML/INI) or `:` (JSON/YAML)
        if idx >= bytes.len() || (bytes[idx] != b'=' && bytes[idx] != b':') {
            cursor = after_key;
            continue;
        }
        let is_colon_sep = bytes[idx] == b':';
        idx += 1;
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= bytes.len() {
            break;
        }
        if bytes[idx] == b'"' || bytes[idx] == b'\'' {
            let quote = bytes[idx];
            let val_start = idx + 1;
            let mut val_end = val_start;
            while val_end < bytes.len() {
                if bytes[val_end] == b'\\' && val_end + 1 < bytes.len() {
                    val_end += 2;
                    continue;
                }
                if bytes[val_end] == quote || bytes[val_end] == b'\n' || bytes[val_end] == b'\r' {
                    break;
                }
                val_end += 1;
            }
            if val_end > val_start {
                result.replace_range(val_start..val_end, replacement);
                cursor = val_start + replacement.len();
            } else {
                cursor = val_start;
            }
        } else if bytes[idx] == b'{' {
            // Nested JSON object such as `{"$oid":"..."}` — replace balanced object with quoted token.
            let val_start = idx;
            let mut depth = 0usize;
            let mut in_str = false;
            let mut escaped = false;
            let mut val_end = None;
            for (rel, ch) in result[val_start..].char_indices() {
                if in_str {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        in_str = false;
                    }
                    continue;
                }
                match ch {
                    '"' => in_str = true,
                    '{' => depth += 1,
                    '}' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            val_end = Some(val_start + rel + ch.len_utf8());
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(end) = val_end {
                let effective = format!("\"{replacement}\"");
                result.replace_range(val_start..end, &effective);
                cursor = val_start + effective.len();
            } else {
                cursor = val_start + 1;
            }
        } else {
            let val_start = idx;
            let val_end = result[val_start..]
                .find([',', '}', ']', '\n', '\r', ' ', '\t', ';'])
                .map_or(result.len(), |offset| val_start + offset);
            let raw_val = &result[val_start..val_end];
            if !raw_val.is_empty() && raw_val != "null" && raw_val != "None" {
                let effective = if is_colon_sep {
                    format!("\"{replacement}\"")
                } else {
                    replacement.to_owned()
                };
                result.replace_range(val_start..val_end, &effective);
                cursor = val_start + effective.len();
            } else {
                cursor = val_end;
            }
        }
    }
    result
}

fn redact_key_value(input: &str, key: &str, replacement: &str) -> String {
    let mut result = input.to_owned();
    let mut cursor = 0;
    while let Some(rel_idx) = result[cursor..].find(key) {
        let val_start = cursor + rel_idx + key.len();
        let val_end = result[val_start..]
            .find(['&', ' ', '\n', '\r', '"', '\'', ';', ')', '}', ']'])
            .map_or(result.len(), |offset| val_start + offset);
        result.replace_range(val_start..val_end, replacement);
        cursor = val_start + replacement.len();
    }
    result
}

fn redact_jwts(input: &str) -> String {
    let mut result = input.to_owned();
    let mut cursor = 0;
    while let Some(rel_idx) = result[cursor..].find("eyJ") {
        let start = cursor + rel_idx;
        let end = result[start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'))
            .map_or(result.len(), |offset| start + offset);
        let candidate = &result[start..end];
        if candidate.matches('.').count() == 2 && candidate.len() >= 20 {
            result.replace_range(start..end, "[REDACTED_JWT]");
            cursor = start + "[REDACTED_JWT]".len();
        } else {
            cursor = start + 3;
        }
    }
    result
}

fn redact_header_line(input: &str, header: &str) -> String {
    let mut result = input.to_owned();
    let mut cursor = 0;
    while let Some(rel_idx) = result[cursor..].find(header) {
        let val_start = cursor + rel_idx + header.len();
        let val_end = result[val_start..]
            .find(['\n', '\r'])
            .map_or(result.len(), |offset| val_start + offset);
        result.replace_range(val_start..val_end, " [REDACTED]");
        cursor = val_start + " [REDACTED]".len();
    }
    result
}

fn redact_webhook_urls(input: &str) -> String {
    let mut result = input.to_owned();
    for needle in [
        "https://discord.com/api/webhooks/",
        "https://discordapp.com/api/webhooks/",
        "https://canary.discord.com/api/webhooks/",
        "https://ptb.discord.com/api/webhooks/",
        "https://hooks.slack.com/",
    ] {
        let mut cursor = 0;
        while let Some(rel_idx) = result[cursor..].find(needle) {
            let start = cursor + rel_idx;
            let end = result[start..]
                .find([' ', '\n', '\r', '"', '\'', ')'])
                .map_or(result.len(), |offset| start + offset);
            result.replace_range(start..end, "[REDACTED_WEBHOOK_URL]");
            cursor = start + "[REDACTED_WEBHOOK_URL]".len();
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_secrets_paths_and_igns() {
        let scrubber =
            PrivacyScrubber::new(vec!["TennoZero".into()], vec!["C:\\Users\\Alice".into()]);
        let raw = "GET https://api.warframe.com/api/inventory.php?accountId=507f1f77bcf86cd799439011&nonce=99887766 \
            Authorization: JWT eyJhbGciOiJIUzI1NiJ9.eyJ1c2VyIjoiYSJ9.signature12345 \
            https://discord.com/api/webhooks/123456/secret-token \
            path=C:\\Users\\Alice\\AppData\\Local\\Warframe player=TennoZero";
        let scrubbed = scrubber.scrub(raw);
        assert!(!scrubbed.contains("507f1f77bcf86cd799439011"));
        assert!(!scrubbed.contains("99887766"));
        assert!(!scrubbed.contains("signature12345"));
        assert!(!scrubbed.contains("secret-token"));
        assert!(!scrubbed.contains("Alice"));
        assert!(!scrubbed.contains("TennoZero"));
    }

    #[test]
    fn default_scrubber_redacts_toml_json_fields_and_escaped_windows_paths() {
        let scrubber = PrivacyScrubber::default();
        let sample = r#"
manual_account_id = "507f1f77bcf86cd799439011"
ee_log_override = "C:\\Users\\Alice\\AppData\\Local\\Warframe\\EE.log"
{"accountId": "607f1f77bcf86cd799439022", "nonce": "1234567890", "player_id": "secret-pid"}
"#;
        let scrubbed = scrubber.scrub(sample);
        assert!(!scrubbed.contains("507f1f77bcf86cd799439011"));
        assert!(!scrubbed.contains("607f1f77bcf86cd799439022"));
        assert!(!scrubbed.contains("1234567890"));
        assert!(!scrubbed.contains("secret-pid"));
        assert!(!scrubbed.contains("Alice"));
        assert!(scrubbed.contains("<USER_HOME>"));

        // Numeric JSON fields must remain valid JSON after redaction.
        let json_in =
            r#"{"accountId": "607f1f77bcf86cd799439022", "nonce": 987654321, "ok": true}"#;
        let json_out = scrubber.scrub(json_in);
        let parsed: serde_json::Value =
            serde_json::from_str(&json_out).expect("redacted JSON remains valid JSON");
        assert_eq!(parsed["accountId"], "[REDACTED]");
        assert_eq!(parsed["nonce"], "[REDACTED]");
        assert_eq!(parsed["ok"], true);

        // Uppercase `AccountId`, nested `{"$oid": "..."}`, and multiline assignments must also redact cleanly.
        let complex_json = r#"{"AccountId": "507f1f77bcf86cd799439011", "nested": {"accountId": {"$oid": "607f1f77bcf86cd799439022"}}, "nonce": 42}"#;
        let scrubbed_struct = scrubber.scrub_json(complex_json);
        let parsed_complex: serde_json::Value =
            serde_json::from_str(&scrubbed_struct).expect("scrub_json yields valid JSON");
        assert_eq!(parsed_complex["AccountId"], "[REDACTED]");
        assert_eq!(parsed_complex["nested"]["accountId"], "[REDACTED]");
        assert_eq!(parsed_complex["nonce"], "[REDACTED]");
        assert!(!scrubbed_struct.contains("507f1f77bcf86cd799439011"));
        assert!(!scrubbed_struct.contains("607f1f77bcf86cd799439022"));

        let multiline = "AccountId =\n  \"507f1f77bcf86cd799439011\"\n{\"accountId\":\n  {\"$oid\": \"607f1f77bcf86cd799439022\"}}";
        let scrubbed_ml = scrubber.scrub(multiline);
        assert!(!scrubbed_ml.contains("507f1f77bcf86cd799439011"));
        assert!(!scrubbed_ml.contains("607f1f77bcf86cd799439022"));
    }
}
