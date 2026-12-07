use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelType {
    Telegram,
    Discord,
    Whatsapp,
}

impl ChannelType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Whatsapp => "whatsapp",
        }
    }

    pub fn from_db(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "telegram" => Some(Self::Telegram),
            "discord" => Some(Self::Discord),
            "whatsapp" => Some(Self::Whatsapp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelMode {
    #[default]
    Webhook,
    Polling,
    Gateway,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelConfig {
    pub mode: ChannelMode,
    pub api_base_url: Option<String>,
    pub gateway_url: Option<String>,
    pub discord_public_key_hex: Option<String>,
    pub whatsapp_phone_number_id: Option<String>,
    pub whatsapp_api_version: Option<String>,
    pub allowed_guild_channel_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelConnectionRecord {
    pub id: String,
    pub channel_type: ChannelType,
    pub name: Option<String>,
    pub external_chat_id: String,
    pub session_id: Option<String>,
    pub default_agent_id: Option<String>,
    pub secret_ref_id: Option<String>,
    pub masked_secret_preview: Option<String>,
    pub webhook_secret_ref_id: Option<String>,
    pub masked_webhook_secret_preview: Option<String>,
    pub allowlist: Vec<String>,
    pub config: ChannelConfig,
    pub enabled: bool,
    pub health_status: String,
    pub last_error: Option<String>,
    pub last_activity_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateChannelInput {
    pub channel_type: ChannelType,
    pub name: Option<String>,
    pub external_chat_id: String,
    pub session_id: Option<String>,
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub allowlist: Vec<String>,
    /// Legacy alias per API-CONTRACT L1312 (`allowlist_json`).
    #[serde(default)]
    pub allowlist_json: Vec<String>,
    pub bot_token: Option<String>,
    pub bot_token_env_var: Option<String>,
    pub webhook_secret: Option<String>,
    pub webhook_secret_env_var: Option<String>,
    #[serde(default)]
    pub config: ChannelConfig,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateChannelInput {
    pub name: Option<Option<String>>,
    pub session_id: Option<Option<String>>,
    pub default_agent_id: Option<Option<String>>,
    pub allowlist: Option<Vec<String>>,
    pub allowlist_json: Option<Vec<String>>,
    pub bot_token: Option<String>,
    pub bot_token_env_var: Option<String>,
    pub webhook_secret: Option<String>,
    pub webhook_secret_env_var: Option<String>,
    pub config: Option<ChannelConfig>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ChannelInboundMedia {
    pub media_type: String,
    pub mime_type: Option<String>,
    pub data_or_url: String,
    pub filename: Option<String>,
    pub duration_secs: Option<u64>,
    pub telegram_file_id: Option<String>,
    pub whatsapp_media_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InboundChannelMessage {
    pub channel_type: ChannelType,
    pub external_chat_id: String,
    pub sender_id: String,
    pub sender_display: Option<String>,
    pub external_message_id: String,
    pub text: String,
    pub extra_match_ids: Vec<String>,
    pub media_attachments: Vec<ChannelInboundMedia>,
}

#[derive(Debug, Clone)]
pub enum WebhookVerificationOutcome {
    ChallengeResponse {
        status: u16,
        content_type: &'static str,
        body: String,
    },
    Messages(Vec<InboundChannelMessage>),
    Ignored,
}

#[derive(Debug, Clone)]
pub struct OutboundChannelMessage {
    pub external_chat_id: String,
    pub text: String,
    pub reply_to_message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelDeliveryReceipt {
    pub delivered_chunks: usize,
    pub external_message_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelHealthReport {
    pub channel_id: String,
    pub health_status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookIngressContext {
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl WebhookIngressContext {
    pub fn from_axum(query: Vec<(String, String)>, headers: &HeaderMap, body: Vec<u8>) -> Self {
        let hdrs = headers
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|s| (k.as_str().to_ascii_lowercase(), s.to_string()))
            })
            .collect();
        Self {
            query,
            headers: hdrs,
            body,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k == &lower)
            .map(|(_, v)| v.as_str())
    }

    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

// ============================================================================
// H8 — Notifications
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationRecord {
    pub id: String,
    pub category: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub target_ref: Option<String>,
    pub action_url: Option<String>,
    pub read_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationPreferences {
    pub quiet_mode: bool,
    pub min_severity: String,
    pub muted_categories: Vec<String>,
    pub channel_forwarding_enabled: bool,
    pub channel_min_severity: String,
    pub forward_categories: Vec<String>,
    pub dedup_window_secs: u64,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            quiet_mode: false,
            min_severity: "info".to_string(),
            muted_categories: Vec::new(),
            channel_forwarding_enabled: true,
            channel_min_severity: "warning".to_string(),
            forward_categories: vec![
                "approval".to_string(),
                "input".to_string(),
                "task".to_string(),
                "budget".to_string(),
                "system".to_string(),
            ],
            dedup_window_secs: 60,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CreateNotificationInput {
    pub category: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub target_ref: Option<String>,
    pub correlation_id: String,
    pub session_id: Option<String>,
}
