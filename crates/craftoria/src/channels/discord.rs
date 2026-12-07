use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_util::sync::CancellationToken;

use crate::channels::adapter::{
    ChannelAdapter, build_guarded_channel_client, chunk_text_utf8, send_channel_http_with_retry,
    verify_hmac_sha256_hex,
};
use crate::channels::models::{
    ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport, ChannelInboundMedia,
    ChannelType, InboundChannelMessage, OutboundChannelMessage, WebhookIngressContext,
    WebhookVerificationOutcome,
};
use crate::core::config::ChannelsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::security::redaction::SecretRedactor;
use crate::tools::ssrf::SsrfPolicy;

const DISCORD_MAX_MESSAGE_CHARS: usize = 2000;

/// Discord Bot & Interactions integration (`H6`, `AC-H6-001`).
///
/// Supports:
/// - Discord Interactions webhooks (`X-Signature-Ed25519` + `X-Signature-Timestamp` via `ring::signature::ED25519`)
/// - Signed HMAC-SHA256 webhook relay (`X-Craftoria-Signature` / `X-Hub-Signature-256`)
/// - Real Discord Gateway WebSocket (`ws://` or TLS `wss://`) for local/NAT deployments
/// - Discord REST v10 messaging (`POST /channels/{id}/messages` with 2000-char chunking)
#[derive(Clone, Default)]
pub struct DiscordAdapter;

impl DiscordAdapter {
    fn base_url<'a>(conn: &'a ChannelConnectionRecord, cfg: &'a ChannelsConfig) -> &'a str {
        conn.config
            .api_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&cfg.discord_api_base_url)
    }

    pub fn gateway_url<'a>(conn: &'a ChannelConnectionRecord, cfg: &'a ChannelsConfig) -> &'a str {
        conn.config
            .gateway_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&cfg.discord_gateway_url)
    }

    pub fn parse_message_create(payload: &Value) -> Option<InboundChannelMessage> {
        let d = payload.get("d").unwrap_or(payload);
        let author = d
            .get("author")
            .or_else(|| d.get("member").and_then(|m| m.get("user")))?;
        if author.get("bot").and_then(|b| b.as_bool()) == Some(true) {
            return None;
        }
        let sender_id = author
            .get("id")
            .and_then(|v| v.as_str())?
            .trim()
            .to_string();
        let sender_name = author
            .get("username")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let channel_id = d
            .get("channel_id")
            .and_then(|v| v.as_str())?
            .trim()
            .to_string();
        let content = d
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let mut media_attachments = Vec::new();
        if let Some(atts) = d.get("attachments").and_then(|v| v.as_array()) {
            for att in atts {
                let ct = att
                    .get("content_type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_lowercase());
                let url_or_data = att
                    .get("data_or_url")
                    .or_else(|| att.get("url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if url_or_data.is_empty() {
                    continue;
                }
                let filename = att
                    .get("filename")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let is_audio = ct.as_deref().is_some_and(|c| c.starts_with("audio/"))
                    || filename.as_deref().is_some_and(|n| {
                        let l = n.to_ascii_lowercase();
                        l.ends_with(".wav")
                            || l.ends_with(".ogg")
                            || l.ends_with(".mp3")
                            || l.ends_with(".m4a")
                    });
                let is_image = ct.as_deref().is_some_and(|c| c.starts_with("image/"))
                    || filename.as_deref().is_some_and(|n| {
                        let l = n.to_ascii_lowercase();
                        l.ends_with(".png")
                            || l.ends_with(".jpg")
                            || l.ends_with(".jpeg")
                            || l.ends_with(".webp")
                    });
                if is_audio || is_image {
                    media_attachments.push(ChannelInboundMedia {
                        media_type: if is_audio {
                            "audio".to_string()
                        } else {
                            "image".to_string()
                        },
                        mime_type: ct,
                        data_or_url: url_or_data,
                        filename,
                        duration_secs: att.get("duration_secs").and_then(|v| v.as_u64()),
                        telegram_file_id: None,
                        whatsapp_media_id: None,
                    });
                }
            }
        }
        if content.is_empty() && media_attachments.is_empty() {
            return None;
        }
        let msg_id = d
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{channel_id}:{sender_id}"));

        Some(InboundChannelMessage {
            channel_type: ChannelType::Discord,
            external_chat_id: channel_id.clone(),
            sender_id,
            sender_display: sender_name,
            external_message_id: msg_id,
            text: content,
            extra_match_ids: vec![channel_id],
            media_attachments,
        })
    }

    /// Connect to Discord Gateway (`wss://` or `ws://`) until cancelled or fatal auth error (`H6`).
    pub async fn run_gateway_once<F, Fut>(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        cfg: &ChannelsConfig,
        cancel: CancellationToken,
        on_message: F,
    ) -> Result<()>
    where
        F: Fn(InboundChannelMessage) -> Fut + Send + Sync,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let raw_url = Self::gateway_url(conn, cfg);
        let parsed = url::Url::parse(raw_url.trim()).map_err(|e| {
            CraftoriaError::validation("INVALID_URL", format!("invalid Discord gateway URL: {e}"))
        })?;
        let http_equiv = match parsed.scheme() {
            "wss" => raw_url.replacen("wss://", "https://", 1),
            "ws" => raw_url.replacen("ws://", "http://", 1),
            other => {
                return Err(CraftoriaError::forbidden(
                    "SSRF_SCHEME_BLOCKED",
                    format!("invalid Discord gateway scheme '{other}'"),
                ));
            }
        };
        let pinned = SsrfPolicy::with_allow_private(cfg.allow_private_endpoints)
            .validate_and_resolve_url(&http_equiv)
            .await?;
        let target_addr = pinned
            .pinned_addrs
            .first()
            .copied()
            .ok_or_else(|| CraftoriaError::Internal("no resolved gateway address".into()))?;

        let tcp = TcpStream::connect(target_addr).await.map_err(|e| {
            CraftoriaError::ProviderUnavailable {
                code: "DISCORD_GATEWAY_UNREACHABLE",
                message: format!("Discord gateway TCP connect failed: {e}"),
                retryable: true,
            }
        })?;

        if parsed.scheme() == "wss" {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let tls_cfg = rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            let connector = TlsConnector::from(Arc::new(tls_cfg));
            let server_name =
                rustls_pki_types::ServerName::try_from(pinned.host.clone()).map_err(|_| {
                    CraftoriaError::validation(
                        "INVALID_HOST",
                        "invalid TLS host for Discord gateway",
                    )
                })?;
            let tls_stream = connector.connect(server_name, tcp).await.map_err(|e| {
                CraftoriaError::ProviderUnavailable {
                    code: "DISCORD_TLS_ERROR",
                    message: format!("Discord gateway TLS handshake failed: {e}"),
                    retryable: true,
                }
            })?;
            let (ws, _) = tokio_tungstenite::client_async(raw_url, tls_stream)
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "DISCORD_WS_ERROR",
                    message: format!("Discord gateway WS handshake failed: {e}"),
                    retryable: true,
                })?;
            run_discord_ws_session(ws, bot_token, cancel, on_message).await
        } else {
            let (ws, _) = tokio_tungstenite::client_async(raw_url, tcp)
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "DISCORD_WS_ERROR",
                    message: format!("Discord gateway WS handshake failed: {e}"),
                    retryable: true,
                })?;
            run_discord_ws_session(ws, bot_token, cancel, on_message).await
        }
    }
}

async fn run_discord_ws_session<S, F, Fut>(
    ws: tokio_tungstenite::WebSocketStream<S>,
    bot_token: &str,
    cancel: CancellationToken,
    on_message: F,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    F: Fn(InboundChannelMessage) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = ()> + Send,
{
    let (mut sink, mut stream) = ws.split();
    let mut seq: Option<u64> = None;
    let mut hb_interval = tokio::time::interval(Duration::from_secs(40));
    hb_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut identified = false;

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = sink.close().await;
                return Ok(());
            }
            _ = hb_interval.tick(), if identified => {
                let hb = serde_json::json!({ "op": 1, "d": seq });
                if sink.send(WsMsg::Text(hb.to_string().into())).await.is_err() {
                    return Err(CraftoriaError::ProviderUnavailable {
                        code: "DISCORD_HEARTBEAT_FAILED",
                        message: "Discord gateway heartbeat send failed".into(),
                        retryable: true,
                    });
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(WsMsg::Text(txt))) => {
                        let Ok(v) = serde_json::from_str::<Value>(&txt) else {
                            continue;
                        };
                        if let Some(s) = v.get("s").and_then(|n| n.as_u64()) {
                            seq = Some(s);
                        }
                        let op = v.get("op").and_then(|n| n.as_u64()).unwrap_or(99);
                        match op {
                            10 => {
                                // HELLO -> set heartbeat & send IDENTIFY (op 2)
                                let ms = v.get("d")
                                    .and_then(|d| d.get("heartbeat_interval"))
                                    .and_then(|n| n.as_u64())
                                    .unwrap_or(41_250)
                                    .clamp(1000, 120_000);
                                hb_interval = tokio::time::interval(Duration::from_millis(ms));
                                hb_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                                hb_interval.tick().await;
                                // Intents: GUILDS(1) | GUILD_MESSAGES(512) | DIRECT_MESSAGES(4096) | MESSAGE_CONTENT(32768) = 37377
                                let ident = serde_json::json!({
                                    "op": 2,
                                    "d": {
                                        "token": bot_token,
                                        "intents": 37377,
                                        "properties": {
                                            "os": std::env::consts::OS,
                                            "browser": "craftoria",
                                            "device": "craftoria"
                                        }
                                    }
                                });
                                if sink.send(WsMsg::Text(ident.to_string().into())).await.is_err() {
                                    return Err(CraftoriaError::ProviderUnavailable {
                                        code: "DISCORD_IDENTIFY_FAILED",
                                        message: "failed to send Discord gateway Identify".into(),
                                        retryable: true,
                                    });
                                }
                                identified = true;
                            }
                            1 => {
                                // Immediate heartbeat request
                                let hb = serde_json::json!({ "op": 1, "d": seq });
                                let _ = sink.send(WsMsg::Text(hb.to_string().into())).await;
                            }
                            7 | 9 => {
                                // Reconnect / Invalid Session
                                return Err(CraftoriaError::ProviderUnavailable {
                                    code: "DISCORD_RECONNECT_REQUESTED",
                                    message: "Discord gateway requested reconnect".into(),
                                    retryable: true,
                                });
                            }
                            0 => {
                                if v.get("t").and_then(|t| t.as_str()) == Some("MESSAGE_CREATE")
                                    && let Some(parsed) = DiscordAdapter::parse_message_create(&v)
                                {
                                    on_message(parsed).await;
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(WsMsg::Close(_))) | None => {
                        return Err(CraftoriaError::ProviderUnavailable {
                            code: "DISCORD_GATEWAY_CLOSED",
                            message: "Discord gateway socket closed".into(),
                            retryable: true,
                        });
                    }
                    _ => {}
                }
            }
        }
    }
}

#[async_trait]
impl ChannelAdapter for DiscordAdapter {
    fn channel_type(&self) -> ChannelType {
        ChannelType::Discord
    }

    async fn verify_and_parse_webhook(
        &self,
        conn: &ChannelConnectionRecord,
        webhook_secret: Option<&str>,
        ctx: &WebhookIngressContext,
    ) -> Result<WebhookVerificationOutcome> {
        let verified = if let (Some(pk_hex), Some(sig_hex), Some(ts)) = (
            conn.config
                .discord_public_key_hex
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
            ctx.header("x-signature-ed25519"),
            ctx.header("x-signature-timestamp"),
        ) {
            is_discord_timestamp_fresh(ts, 300)
                && verify_discord_ed25519(pk_hex, ts, &ctx.body, sig_hex)
        } else if let (Some(sec), Some(sig)) = (
            webhook_secret.filter(|s| !s.is_empty()),
            ctx.header("x-craftoria-signature")
                .or_else(|| ctx.header("x-hub-signature-256")),
        ) {
            verify_hmac_sha256_hex(sec, &ctx.body, sig)
        } else {
            false
        };

        if !verified {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        }

        let payload: Value = serde_json::from_slice(&ctx.body).map_err(|_| {
            CraftoriaError::bad_request("INVALID_JSON", "discord webhook body must be valid JSON")
        })?;

        // Discord Interactions PING (`type == 1`).
        if payload.get("type").and_then(|t| t.as_u64()) == Some(1) {
            return Ok(WebhookVerificationOutcome::ChallengeResponse {
                status: 200,
                content_type: "application/json",
                body: serde_json::json!({ "type": 1 }).to_string(),
            });
        }

        // Interaction Application Command (`type == 2`).
        if payload.get("type").and_then(|t| t.as_u64()) == Some(2)
            && let Some(msg) = parse_discord_interaction(&payload)
        {
            return Ok(WebhookVerificationOutcome::Messages(vec![msg]));
        }

        match Self::parse_message_create(&payload) {
            Some(msg) => Ok(WebhookVerificationOutcome::Messages(vec![msg])),
            None => Ok(WebhookVerificationOutcome::Ignored),
        }
    }

    async fn send_message(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        msg: &OutboundChannelMessage,
        cfg: &ChannelsConfig,
        redactor: &SecretRedactor,
    ) -> Result<ChannelDeliveryReceipt> {
        let base = Self::base_url(conn, cfg).trim_end_matches('/');
        let timeout = Duration::from_secs(cfg.http_timeout_secs);
        let client =
            build_guarded_channel_client(base, cfg.allow_private_endpoints, timeout).await?;
        if msg.external_chat_id.is_empty()
            || !msg
                .external_chat_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(CraftoriaError::validation(
                "INVALID_CHANNEL_ID",
                "discord external_chat_id contains invalid URL characters",
            ));
        }
        let url = format!("{base}/channels/{}/messages", msg.external_chat_id);

        let chunks = chunk_text_utf8(&msg.text, DISCORD_MAX_MESSAGE_CHARS);
        let mut ext_ids = Vec::with_capacity(chunks.len());
        for (idx, chunk) in chunks.iter().enumerate() {
            let mut body = serde_json::json!({ "content": chunk });
            if idx == 0
                && let Some(reply_id) = &msg.reply_to_message_id
                && !reply_id.trim().is_empty()
            {
                body["message_reference"] = serde_json::json!({ "message_id": reply_id });
            }
            let (status, resp_body) = send_channel_http_with_retry(
                &client,
                Method::POST,
                &url,
                Some(("Bot", bot_token)),
                Some(&body),
                redactor,
            )
            .await?;
            if !(200..300).contains(&status) {
                return Err(CraftoriaError::ProviderUnavailable {
                    code: "DISCORD_DELIVERY_FAILED",
                    message: format!("discord sendMessage returned HTTP {status}: {resp_body}"),
                    retryable: status == 429 || status >= 500,
                });
            }
            if let Ok(v) = serde_json::from_str::<Value>(&resp_body)
                && let Some(id) = v.get("id").and_then(|s| s.as_str())
            {
                ext_ids.push(id.to_string());
            }
        }

        Ok(ChannelDeliveryReceipt {
            delivered_chunks: chunks.len(),
            external_message_ids: ext_ids,
        })
    }

    async fn probe_health(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        cfg: &ChannelsConfig,
        redactor: &SecretRedactor,
    ) -> Result<ChannelHealthReport> {
        let base = Self::base_url(conn, cfg).trim_end_matches('/');
        let timeout = Duration::from_secs(cfg.http_timeout_secs);
        let client =
            build_guarded_channel_client(base, cfg.allow_private_endpoints, timeout).await?;
        let url = format!("{base}/users/@me");
        match send_channel_http_with_retry(
            &client,
            Method::GET,
            &url,
            Some(("Bot", bot_token)),
            None,
            redactor,
        )
        .await
        {
            Ok((200, body)) => Ok(ChannelHealthReport {
                channel_id: conn.id.clone(),
                health_status: "healthy".to_string(),
                detail: body,
            }),
            Ok((status, body)) => Ok(ChannelHealthReport {
                channel_id: conn.id.clone(),
                health_status: "degraded".to_string(),
                detail: format!("HTTP {status}: {body}"),
            }),
            Err(e) => Ok(ChannelHealthReport {
                channel_id: conn.id.clone(),
                health_status: "disconnected".to_string(),
                detail: e.client_message(),
            }),
        }
    }
}

pub fn is_discord_timestamp_fresh(timestamp: &str, max_skew_secs: u64) -> bool {
    let Ok(epoch) = timestamp.trim().parse::<i64>() else {
        return false;
    };
    let Some(ts) = chrono::DateTime::from_timestamp(epoch, 0) else {
        return false;
    };
    (chrono::Utc::now() - ts).num_seconds().unsigned_abs() <= max_skew_secs
}

pub fn verify_discord_ed25519(
    public_key_hex: &str,
    timestamp: &str,
    raw_body: &[u8],
    sig_hex: &str,
) -> bool {
    let Ok(pk_bytes) = hex::decode(public_key_hex.trim()) else {
        return false;
    };
    let Ok(sig_bytes) = hex::decode(sig_hex.trim()) else {
        return false;
    };
    let mut message = Vec::with_capacity(timestamp.len() + raw_body.len());
    message.extend_from_slice(timestamp.as_bytes());
    message.extend_from_slice(raw_body);
    let key = UnparsedPublicKey::new(&ED25519, &pk_bytes);
    key.verify(&message, &sig_bytes).is_ok()
}

fn parse_discord_interaction(payload: &Value) -> Option<InboundChannelMessage> {
    let user_obj = payload
        .get("member")
        .and_then(|m| m.get("user"))
        .or_else(|| payload.get("user"))?;
    if user_obj.get("bot").and_then(|b| b.as_bool()) == Some(true) {
        return None;
    }
    let sender_id = user_obj.get("id").and_then(|v| v.as_str())?.to_string();
    let sender_name = user_obj
        .get("username")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let channel_id = payload
        .get("channel_id")
        .and_then(|v| v.as_str())?
        .to_string();
    let int_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| "discord_int".to_string());
    let data = payload.get("data")?;
    let cmd_name = data.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let opt_text = data
        .get("options")
        .and_then(|o| o.as_array())
        .and_then(|arr| arr.first())
        .and_then(|first| first.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let text = if cmd_name.is_empty() {
        opt_text.to_string()
    } else if opt_text.is_empty() {
        format!("/{cmd_name}")
    } else if cmd_name == "ask" || cmd_name == "prompt" {
        opt_text.to_string()
    } else {
        format!("/{cmd_name} {opt_text}")
    };
    if text.trim().is_empty() {
        return None;
    }

    Some(InboundChannelMessage {
        channel_type: ChannelType::Discord,
        external_chat_id: channel_id.clone(),
        sender_id,
        sender_display: sender_name,
        external_message_id: int_id,
        text,
        extra_match_ids: vec![channel_id],
        media_attachments: Vec::new(),
    })
}
