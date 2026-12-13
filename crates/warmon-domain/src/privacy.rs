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

        // 1. Redact explicit OS user paths (raw, forward-slash, and URL-encoded variants).
        for path in &self.os_user_paths {
            let slash = path.replace('\\', "/");
            let encoded = percent_encode_path(&slash);
            for variant in [path.as_str(), slash.as_str(), encoded.as_str()] {
                if !variant.is_empty() {
                    out = out.replace(variant, "<USER_DIR>");
                }
            }
        }

        // 2. Redact Windows / Linux home paths generically (`C:\Users\<name>` / `/home/<name>`).
        out = redact_generic_home_paths(&out);

        // 3. Redact DE query parameters (`accountId=...`, `nonce=...`, `playerId=...`).
        for key in ["accountId=", "nonce=", "playerId=", "cf_clearance="] {
            out = redact_key_value(&out, key, "[REDACTED]");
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
    for prefix in ["C:\\Users\\", "C:/Users/", "/home/", "/Users/"] {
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
}
