use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;

use crate::channels::adapter::{
    ChannelAdapter, build_guarded_channel_client, chunk_text_utf8, ct_eq_str,
    normalize_channel_identity, send_channel_http_with_retry, verify_hmac_sha256_hex,
};
use crate::channels::models::{
    ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport, ChannelInboundMedia,
    ChannelType, InboundChannelMessage, OutboundChannelMessage, WebhookIngressContext,
    WebhookVerificationOutcome,
};
use crate::core::config::ChannelsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::security::redaction::SecretRedactor;

const WHATSAPP_MAX_MESSAGE_CHARS: usize = 4096;

/// WhatsApp Business Cloud API integration (`H7`, `AC-H7-001`).
///
/// Supports:
/// - Meta webhook challenge verification (`GET ?hub.mode=subscribe&hub.verify_token=...&hub.challenge=...`)
/// - Strict Meta payload authentication (`X-Hub-Signature-256: sha256=<hex>`)
/// - Sender phone / WA ID normalization & strict allowlisting (`FR-H7-001`)
/// - Outbound messaging via `POST /{phone_number_id}/messages` with `I4` bearer protection
#[derive(Clone, Default)]
pub struct WhatsappAdapter;

impl WhatsappAdapter {
    fn base_url<'a>(conn: &'a ChannelConnectionRecord, cfg: &'a ChannelsConfig) -> &'a str {
        conn.config
            .api_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&cfg.whatsapp_api_base_url)
    }

    pub fn verify_hub_challenge(
        verify_secret: Option<&str>,
        ctx: &WebhookIngressContext,
    ) -> Result<WebhookVerificationOutcome> {
        let Some(expected) = verify_secret.filter(|s| !s.is_empty()) else {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        };
        let mode = ctx.query_param("hub.mode").unwrap_or("");
        let token = ctx.query_param("hub.verify_token").unwrap_or("");
        let challenge = ctx.query_param("hub.challenge").unwrap_or("");
        if mode == "subscribe" && !challenge.is_empty() && ct_eq_str(token, expected) {
            return Ok(WebhookVerificationOutcome::ChallengeResponse {
                status: 200,
                content_type: "text/plain; charset=utf-8",
                body: challenge.to_string(),
            });
        }
        Err(CraftoriaError::forbidden(
            "INVALID_WEBHOOK_CHALLENGE",
            "WhatsApp webhook verify token mismatch",
        ))
    }
}

#[async_trait]
impl ChannelAdapter for WhatsappAdapter {
    fn channel_type(&self) -> ChannelType {
        ChannelType::Whatsapp
    }

    async fn verify_and_parse_webhook(
        &self,
        conn: &ChannelConnectionRecord,
        webhook_secret: Option<&str>,
        ctx: &WebhookIngressContext,
    ) -> Result<WebhookVerificationOutcome> {
        // Handle Meta GET subscription challenge cleanly when `hub.mode` query param is present.
        if ctx.query_param("hub.mode").is_some() {
            return Self::verify_hub_challenge(webhook_secret, ctx);
        }

        let Some(secret) = webhook_secret.filter(|s| !s.is_empty()) else {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        };
        let Some(sig) = ctx
            .header("x-hub-signature-256")
            .or_else(|| ctx.header("x-craftoria-signature"))
        else {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        };
        if !verify_hmac_sha256_hex(secret, &ctx.body, sig) {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        }

        let payload: Value = serde_json::from_slice(&ctx.body).map_err(|_| {
            CraftoriaError::bad_request("INVALID_JSON", "whatsapp webhook body must be valid JSON")
        })?;

        let msgs = parse_whatsapp_cloud_payload(conn, &payload);
        if msgs.is_empty() {
            Ok(WebhookVerificationOutcome::Ignored)
        } else {
            Ok(WebhookVerificationOutcome::Messages(msgs))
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
        let phone_id = conn
            .config
            .whatsapp_phone_number_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(conn.external_chat_id.as_str());
        if phone_id.is_empty()
            || !phone_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(CraftoriaError::validation(
                "INVALID_CHANNEL_ID",
                "whatsapp phone_number_id contains invalid URL characters",
            ));
        }
        let url = format!("{base}/{phone_id}/messages");
        let recipient = normalize_channel_identity(ChannelType::Whatsapp, &msg.external_chat_id);

        let chunks = chunk_text_utf8(&msg.text, WHATSAPP_MAX_MESSAGE_CHARS);
        let mut ext_ids = Vec::with_capacity(chunks.len());
        for (idx, chunk) in chunks.iter().enumerate() {
            let mut body = serde_json::json!({
                "messaging_product": "whatsapp",
                "recipient_type": "individual",
                "to": recipient,
                "type": "text",
                "text": { "preview_url": false, "body": chunk },
            });
            if idx == 0
                && let Some(reply_id) = &msg.reply_to_message_id
                && !reply_id.trim().is_empty()
            {
                body["context"] = serde_json::json!({ "message_id": reply_id });
            }

            let (status, resp_body) = send_channel_http_with_retry(
                &client,
                Method::POST,
                &url,
                Some(("Bearer", bot_token)),
                Some(&body),
                redactor,
            )
            .await?;
            if !(200..300).contains(&status) {
                return Err(CraftoriaError::ProviderUnavailable {
                    code: "WHATSAPP_DELIVERY_FAILED",
                    message: format!("whatsapp send returned HTTP {status}: {resp_body}"),
                    retryable: status == 429 || status >= 500,
                });
            }
            if let Ok(v) = serde_json::from_str::<Value>(&resp_body)
                && let Some(id) = v
                    .get("messages")
                    .and_then(|m| m.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|first| first.get("id"))
                    .and_then(|s| s.as_str())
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
        let phone_id = conn
            .config
            .whatsapp_phone_number_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(conn.external_chat_id.as_str());
        let url = format!("{base}/{phone_id}");
        match send_channel_http_with_retry(
            &client,
            Method::GET,
            &url,
            Some(("Bearer", bot_token)),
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

fn parse_whatsapp_cloud_payload(
    conn: &ChannelConnectionRecord,
    payload: &Value,
) -> Vec<InboundChannelMessage> {
    let mut out = Vec::new();
    let Some(entries) = payload.get("entry").and_then(|v| v.as_array()) else {
        // Also support clean bridge format `{ "from": "...", "text": "...", "message_id": "..." }`
        if let (Some(from), Some(text)) = (
            payload.get("from").and_then(|v| v.as_str()),
            payload.get("text").and_then(|v| v.as_str()),
        ) && !text.trim().is_empty()
        {
            let msg_id = payload
                .get("message_id")
                .or_else(|| payload.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("wa_msg")
                .to_string();
            let norm = normalize_channel_identity(ChannelType::Whatsapp, from);
            out.push(InboundChannelMessage {
                channel_type: ChannelType::Whatsapp,
                external_chat_id: norm.clone(),
                sender_id: norm,
                sender_display: None,
                external_message_id: msg_id,
                text: text.trim().to_string(),
                extra_match_ids: vec![conn.external_chat_id.clone()],
                media_attachments: Vec::new(),
            });
        }
        return out;
    };

    for entry in entries {
        let Some(changes) = entry.get("changes").and_then(|v| v.as_array()) else {
            continue;
        };
        for change in changes {
            let Some(val) = change.get("value") else {
                continue;
            };
            let phone_id = val
                .get("metadata")
                .and_then(|m| m.get("phone_number_id"))
                .and_then(|s| s.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| conn.external_chat_id.clone());

            let contact_name = val
                .get("contacts")
                .and_then(|c| c.as_array())
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("profile"))
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                .map(str::to_string);

            let Some(messages) = val.get("messages").and_then(|v| v.as_array()) else {
                continue;
            };
            for m in messages {
                let Some(from_raw) = m.get("from").and_then(|s| s.as_str()) else {
                    continue;
                };
                let text = m
                    .get("text")
                    .and_then(|t| t.get("body"))
                    .and_then(|b| b.as_str())
                    .or_else(|| {
                        m.get("button")
                            .and_then(|b| b.get("text"))
                            .and_then(|t| t.as_str())
                    })
                    .map(str::trim)
                    .unwrap_or("");
                let mut media_attachments = Vec::new();
                if let Some(aud) = m.get("audio") {
                    let media_id = aud.get("id").and_then(|v| v.as_str()).map(str::to_string);
                    let data_or_url = aud
                        .get("data_or_url")
                        .or_else(|| aud.get("url"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if media_id.is_some() || !data_or_url.is_empty() {
                        media_attachments.push(ChannelInboundMedia {
                            media_type: "audio".to_string(),
                            mime_type: aud
                                .get("mime_type")
                                .and_then(|v| v.as_str())
                                .map(str::to_string),
                            data_or_url,
                            filename: None,
                            duration_secs: None,
                            telegram_file_id: None,
                            whatsapp_media_id: media_id,
                        });
                    }
                }
                if text.is_empty() && media_attachments.is_empty() {
                    continue;
                }
                let msg_id = m
                    .get("id")
                    .and_then(|s| s.as_str())
                    .unwrap_or("wa_msg")
                    .to_string();
                let sender_norm = normalize_channel_identity(ChannelType::Whatsapp, from_raw);
                out.push(InboundChannelMessage {
                    channel_type: ChannelType::Whatsapp,
                    external_chat_id: sender_norm.clone(),
                    sender_id: sender_norm,
                    sender_display: contact_name.clone(),
                    external_message_id: msg_id,
                    text: text.to_string(),
                    extra_match_ids: vec![phone_id.clone(), from_raw.to_string()],
                    media_attachments,
                });
            }
        }
    }
    out
}
