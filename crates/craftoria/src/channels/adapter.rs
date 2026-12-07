use std::time::Duration;

use async_trait::async_trait;
use hmac::{Hmac, Mac};
use reqwest::Method;
use sha2::Sha256;
use subtle::ConstantTimeEq;
use url::Url;

use crate::channels::models::{
    ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport, ChannelType,
    OutboundChannelMessage, WebhookIngressContext, WebhookVerificationOutcome,
};
use crate::core::config::ChannelsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::security::redaction::SecretRedactor;
use crate::tools::ssrf::SsrfPolicy;

type HmacSha256 = Hmac<Sha256>;

/// Provider-agnostic adapter trait for Telegram (`H5`), Discord (`H6`), and WhatsApp (`H7`).
#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    fn channel_type(&self) -> ChannelType;

    async fn verify_and_parse_webhook(
        &self,
        conn: &ChannelConnectionRecord,
        webhook_secret: Option<&str>,
        ctx: &WebhookIngressContext,
    ) -> Result<WebhookVerificationOutcome>;

    async fn send_message(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        msg: &OutboundChannelMessage,
        cfg: &ChannelsConfig,
        redactor: &SecretRedactor,
    ) -> Result<ChannelDeliveryReceipt>;

    async fn probe_health(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        cfg: &ChannelsConfig,
        redactor: &SecretRedactor,
    ) -> Result<ChannelHealthReport>;
}

/// Resolve and SSRF-check a channel HTTP base URL, returning a pinned `reqwest::Client`.
pub async fn build_guarded_channel_client(
    raw_url: &str,
    allow_private: bool,
    timeout: Duration,
) -> Result<reqwest::Client> {
    let policy = SsrfPolicy::with_allow_private(allow_private);
    let pinned = policy.validate_and_resolve_url(raw_url).await?;
    policy.build_pinned_client(&pinned, timeout)
}

/// Validate a channel HTTP base URL upfront (e.g. on channel creation/update) for safe scheme & host.
pub fn validate_channel_url_syntax(raw_url: &str, allow_ws_schemes: bool) -> Result<Url> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| {
        CraftoriaError::validation("INVALID_CHANNEL_URL", format!("invalid channel URL: {e}"))
    })?;
    let valid_scheme = if allow_ws_schemes {
        matches!(parsed.scheme(), "http" | "https" | "ws" | "wss")
    } else {
        matches!(parsed.scheme(), "http" | "https")
    };
    if !valid_scheme {
        return Err(CraftoriaError::forbidden(
            "SSRF_SCHEME_BLOCKED",
            format!("unsupported scheme '{}' for channel URL", parsed.scheme()),
        ));
    }
    if parsed.host_str().is_none() {
        return Err(CraftoriaError::validation(
            "INVALID_CHANNEL_URL",
            "channel URL missing host",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CraftoriaError::forbidden(
            "SSRF_CREDENTIALS_BLOCKED",
            "embedded credentials are not permitted in channel URLs",
        ));
    }
    Ok(parsed)
}

/// Execute an HTTP call with bounded exponential backoff on transient `429`/`5xx`/transport errors (`F8`).
pub async fn send_channel_http_with_retry(
    client: &reqwest::Client,
    method: Method,
    url: &str,
    bearer_auth: Option<(&str, &str)>,
    json_body: Option<&serde_json::Value>,
    redactor: &SecretRedactor,
) -> Result<(u16, String)> {
    let mut attempt: u32 = 0;
    let max_attempts: u32 = 3;
    let mut delay_ms: u64 = 150;

    loop {
        attempt += 1;
        let mut req = client.request(method.clone(), url);
        if let Some((prefix, tok)) = bearer_auth {
            let hdr_val = if prefix.is_empty() {
                tok.to_string()
            } else {
                format!("{prefix} {tok}")
            };
            req = req.header("authorization", hdr_val);
        }
        if let Some(body) = json_body {
            req = req.json(body);
        }

        match req.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let retry_after_ms = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .map(|secs| secs.min(10) * 1000);
                let text = resp.text().await.unwrap_or_default();
                let scrubbed = redactor.redact_str(&text);

                if (status == 429 || status >= 500) && attempt < max_attempts {
                    tokio::time::sleep(Duration::from_millis(retry_after_ms.unwrap_or(delay_ms)))
                        .await;
                    delay_ms = (delay_ms * 2).min(2000);
                    continue;
                }
                return Ok((status, scrubbed));
            }
            Err(err) => {
                let scrubbed_err = redactor.redact_str(&err.to_string());
                if attempt < max_attempts {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    delay_ms = (delay_ms * 2).min(2000);
                    continue;
                }
                return Err(CraftoriaError::ProviderUnavailable {
                    code: "CHANNEL_TRANSPORT_ERROR",
                    message: format!("channel HTTP request failed: {scrubbed_err}"),
                    retryable: true,
                });
            }
        }
    }
}

/// Split text cleanly on character/line boundaries so each chunk respects provider limits (e.g. Discord 2000, Telegram 4096).
pub fn chunk_text_utf8(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(64);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec!["(empty response)".to_string()];
    }
    if trimmed.chars().count() <= limit {
        return vec![trimmed.to_string()];
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;

    for line in trimmed.split_inclusive('\n') {
        let line_chars = line.chars().count();
        if current_chars + line_chars <= limit {
            current.push_str(line);
            current_chars += line_chars;
            continue;
        }
        if !current.is_empty() {
            chunks.push(current.trim_end_matches('\n').to_string());
            current.clear();
            current_chars = 0;
        }
        if line_chars <= limit {
            current.push_str(line);
            current_chars = line_chars;
        } else {
            // Line itself exceeds max_chars; split by char count safely.
            let mut slice = String::new();
            let mut count = 0usize;
            for ch in line.chars() {
                slice.push(ch);
                count += 1;
                if count >= limit {
                    chunks.push(slice);
                    slice = String::new();
                    count = 0;
                }
            }
            if !slice.is_empty() {
                current = slice;
                current_chars = count;
            }
        }
    }
    if !current.is_empty() {
        chunks.push(current.trim_end_matches('\n').to_string());
    }
    chunks
}

pub fn ct_eq_str(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn verify_hmac_sha256_hex(secret: &str, payload: &[u8], provided_sig: &str) -> bool {
    let hex_part = provided_sig
        .trim()
        .strip_prefix("sha256=")
        .unwrap_or(provided_sig.trim());
    let Ok(sig_bytes) = hex::decode(hex_part) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(payload);
    mac.verify_slice(&sig_bytes).is_ok()
}

/// Normalize sender identifier (e.g. phone digits for WhatsApp or exact trimmed ID for Telegram/Discord).
pub fn normalize_channel_identity(channel_type: ChannelType, raw: &str) -> String {
    let trimmed = raw.trim();
    match channel_type {
        ChannelType::Whatsapp => {
            let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                trimmed.to_string()
            } else {
                digits
            }
        }
        ChannelType::Telegram | ChannelType::Discord => trimmed.to_string(),
    }
}

pub fn allowlist_matches(
    channel_type: ChannelType,
    allowlist: &[String],
    candidates: &[&str],
) -> bool {
    if allowlist.is_empty() {
        return false;
    }
    let normalized_allow: Vec<String> = allowlist
        .iter()
        .map(|a| normalize_channel_identity(channel_type, a))
        .filter(|a| !a.is_empty())
        .collect();
    for cand in candidates {
        let norm = normalize_channel_identity(channel_type, cand);
        if !norm.is_empty() && normalized_allow.iter().any(|allowed| allowed == &norm) {
            return true;
        }
    }
    false
}
