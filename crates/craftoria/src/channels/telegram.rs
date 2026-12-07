use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;
use std::time::Duration;

use crate::channels::adapter::{
    ChannelAdapter, build_guarded_channel_client, chunk_text_utf8, ct_eq_str,
    send_channel_http_with_retry,
};
use crate::channels::models::{
    ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport, ChannelInboundMedia,
    ChannelType, InboundChannelMessage, OutboundChannelMessage, WebhookIngressContext,
    WebhookVerificationOutcome,
};
use crate::core::config::ChannelsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::security::redaction::SecretRedactor;

const TELEGRAM_MAX_MESSAGE_CHARS: usize = 4096;

/// Telegram Bot API integration (`H5`, `AC-H5-001`).
#[derive(Clone, Default)]
pub struct TelegramAdapter;

impl TelegramAdapter {
    fn base_url<'a>(conn: &'a ChannelConnectionRecord, cfg: &'a ChannelsConfig) -> &'a str {
        conn.config
            .api_base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&cfg.telegram_api_base_url)
    }

    pub fn parse_updates_json(val: &Value) -> Result<(Option<i64>, Vec<InboundChannelMessage>)> {
        let mut max_update_id: Option<i64> = None;
        let mut msgs = Vec::new();
        let arr = val
            .get("result")
            .and_then(|v| v.as_array())
            .ok_or_else(|| CraftoriaError::ProviderUnavailable {
                code: "TELEGRAM_INVALID_RESPONSE",
                message: "telegram getUpdates response missing result array".into(),
                retryable: true,
            })?;
        for upd in arr {
            if let Some(uid) = upd.get("update_id").and_then(|v| v.as_i64()) {
                max_update_id = Some(max_update_id.map_or(uid, |prev| prev.max(uid)));
            }
            if let Some(msg) = parse_telegram_update_item(upd) {
                msgs.push(msg);
            }
        }
        Ok((max_update_id, msgs))
    }

    pub async fn poll_updates(
        &self,
        conn: &ChannelConnectionRecord,
        bot_token: &str,
        offset: Option<i64>,
        cfg: &ChannelsConfig,
        redactor: &SecretRedactor,
    ) -> Result<(Option<i64>, Vec<InboundChannelMessage>)> {
        let base = Self::base_url(conn, cfg).trim_end_matches('/');
        let timeout = Duration::from_secs(cfg.http_timeout_secs.max(5));
        let client =
            build_guarded_channel_client(base, cfg.allow_private_endpoints, timeout).await?;
        let url = match offset {
            Some(off) => format!("{base}/bot{bot_token}/getUpdates?offset={off}&timeout=5"),
            None => format!("{base}/bot{bot_token}/getUpdates?timeout=5"),
        };
        let (status, body) =
            send_channel_http_with_retry(&client, Method::GET, &url, None, None, redactor).await?;
        if status != 200 {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "TELEGRAM_API_ERROR",
                message: format!("telegram getUpdates returned HTTP {status}: {body}"),
                retryable: status == 429 || status >= 500,
            });
        }
        let json: Value =
            serde_json::from_str(&body).map_err(|_| CraftoriaError::ProviderUnavailable {
                code: "TELEGRAM_INVALID_JSON",
                message: "telegram getUpdates returned invalid JSON".into(),
                retryable: true,
            })?;
        Self::parse_updates_json(&json)
    }
}

#[async_trait]
impl ChannelAdapter for TelegramAdapter {
    fn channel_type(&self) -> ChannelType {
        ChannelType::Telegram
    }

    async fn verify_and_parse_webhook(
        &self,
        _conn: &ChannelConnectionRecord,
        webhook_secret: Option<&str>,
        ctx: &WebhookIngressContext,
    ) -> Result<WebhookVerificationOutcome> {
        let Some(expected) = webhook_secret.filter(|s| !s.is_empty()) else {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        };
        let Some(provided) = ctx.header("x-telegram-bot-api-secret-token") else {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        };
        if !ct_eq_str(provided, expected) {
            return Err(CraftoriaError::Unauthorized(
                "INVALID_CHANNEL_SIGNATURE".to_string(),
            ));
        }

        let payload: Value = serde_json::from_slice(&ctx.body).map_err(|_| {
            CraftoriaError::bad_request("INVALID_JSON", "telegram webhook body must be valid JSON")
        })?;

        match parse_telegram_update_item(&payload) {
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
        let url = format!("{base}/bot{bot_token}/sendMessage");

        let chunks = chunk_text_utf8(&msg.text, TELEGRAM_MAX_MESSAGE_CHARS);
        let mut ext_ids = Vec::with_capacity(chunks.len());
        for (idx, chunk) in chunks.iter().enumerate() {
            let mut body = serde_json::json!({
                "chat_id": msg.external_chat_id,
                "text": chunk,
            });
            if idx == 0
                && let Some(reply_id) = &msg.reply_to_message_id
                && let Ok(parsed_id) = reply_id.parse::<i64>()
            {
                body["reply_to_message_id"] = serde_json::json!(parsed_id);
            }

            let (status, resp_body) = send_channel_http_with_retry(
                &client,
                Method::POST,
                &url,
                None,
                Some(&body),
                redactor,
            )
            .await?;
            if !(200..300).contains(&status) {
                return Err(CraftoriaError::ProviderUnavailable {
                    code: "TELEGRAM_DELIVERY_FAILED",
                    message: format!("telegram sendMessage returned HTTP {status}: {resp_body}"),
                    retryable: status == 429 || status >= 500,
                });
            }
            if let Ok(v) = serde_json::from_str::<Value>(&resp_body)
                && let Some(mid) = v
                    .get("result")
                    .and_then(|r| r.get("message_id"))
                    .and_then(|m| m.as_i64())
            {
                ext_ids.push(mid.to_string());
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
        let url = format!("{base}/bot{bot_token}/getMe");
        match send_channel_http_with_retry(&client, Method::GET, &url, None, None, redactor).await {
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

fn parse_telegram_update_item(upd: &Value) -> Option<InboundChannelMessage> {
    let update_id = upd
        .get("update_id")
        .and_then(|v| v.as_i64())
        .map(|n| n.to_string());

    if let Some(msg) = upd.get("message").or_else(|| upd.get("edited_message")) {
        if msg
            .get("from")
            .and_then(|f| f.get("is_bot"))
            .and_then(|b| b.as_bool())
            == Some(true)
        {
            return None;
        }
        let text = msg
            .get("text")
            .or_else(|| msg.get("caption"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        let mut media_attachments = Vec::new();
        if let Some(voice) = msg.get("voice") {
            let file_id = voice
                .get("file_id")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let data_or_url = voice
                .get("data_or_url")
                .or_else(|| voice.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if file_id.is_some() || !data_or_url.is_empty() {
                media_attachments.push(ChannelInboundMedia {
                    media_type: "audio".to_string(),
                    mime_type: voice
                        .get("mime_type")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .or_else(|| Some("audio/ogg".to_string())),
                    data_or_url,
                    filename: Some("voice.ogg".to_string()),
                    duration_secs: voice.get("duration").and_then(|v| v.as_u64()),
                    telegram_file_id: file_id,
                    whatsapp_media_id: None,
                });
            }
        }
        if let Some(audio) = msg.get("audio") {
            let file_id = audio
                .get("file_id")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let data_or_url = audio
                .get("data_or_url")
                .or_else(|| audio.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if file_id.is_some() || !data_or_url.is_empty() {
                media_attachments.push(ChannelInboundMedia {
                    media_type: "audio".to_string(),
                    mime_type: audio
                        .get("mime_type")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    data_or_url,
                    filename: audio
                        .get("file_name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    duration_secs: audio.get("duration").and_then(|v| v.as_u64()),
                    telegram_file_id: file_id,
                    whatsapp_media_id: None,
                });
            }
        }

        if text.is_empty() && media_attachments.is_empty() {
            return None;
        }
        let chat_id = extract_json_id_str(msg.get("chat")?.get("id")?)?;
        let from_obj = msg.get("from")?;
        let sender_id = extract_json_id_str(from_obj.get("id")?)?;
        let username = from_obj
            .get("username")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let msg_id = msg
            .get("message_id")
            .and_then(extract_json_id_str)
            .or(update_id.clone())
            .unwrap_or_else(|| "tg_msg".to_string());
        let ext_event_id = update_id.unwrap_or_else(|| format!("{chat_id}:{msg_id}"));

        let mut extra = vec![chat_id.clone()];
        if let Some(u) = &username {
            extra.push(u.clone());
            extra.push(format!("@{u}"));
        }
        return Some(InboundChannelMessage {
            channel_type: ChannelType::Telegram,
            external_chat_id: chat_id,
            sender_id,
            sender_display: username,
            external_message_id: ext_event_id,
            text,
            extra_match_ids: extra,
            media_attachments,
        });
    }

    if let Some(cb) = upd.get("callback_query") {
        let data = cb.get("data").and_then(|v| v.as_str())?.trim().to_string();
        if data.is_empty() {
            return None;
        }
        let from_obj = cb.get("from")?;
        let sender_id = extract_json_id_str(from_obj.get("id")?)?;
        let username = from_obj
            .get("username")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let chat_id = cb
            .get("message")
            .and_then(|m| m.get("chat"))
            .and_then(|c| c.get("id"))
            .and_then(extract_json_id_str)
            .unwrap_or_else(|| sender_id.clone());
        let cb_id = cb
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or(update_id)
            .unwrap_or_else(|| "tg_cb".to_string());

        let mut extra = vec![chat_id.clone()];
        if let Some(u) = &username {
            extra.push(u.clone());
        }
        return Some(InboundChannelMessage {
            channel_type: ChannelType::Telegram,
            external_chat_id: chat_id,
            sender_id,
            sender_display: username,
            external_message_id: cb_id,
            text: data,
            extra_match_ids: extra,
            media_attachments: Vec::new(),
        });
    }

    None
}

fn extract_json_id_str(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        Some(s.trim().to_string())
    } else {
        v.as_i64().map(|n| n.to_string())
    }
}
