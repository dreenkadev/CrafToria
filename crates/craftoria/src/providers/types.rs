use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::types::MessageRole;
use crate::tools::ToolSpecForModel;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaAttachment {
    pub attachment_type: String,
    pub mime_type: Option<String>,
    pub data_or_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRequest {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderMessage {
    pub role: MessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MediaAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedChatRequest {
    pub model_name: String,
    pub messages: Vec<ProviderMessage>,
    #[serde(default)]
    pub tools: Vec<ToolSpecForModel>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub stream: bool,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// True when the provider omitted usage and Craftoria estimated token counts (`FR-K5-002`).
    pub is_estimated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedChatResponse {
    pub content: String,
    pub tool_calls: Vec<ToolCallRequest>,
    pub finish_reason: String,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone)]
pub enum StreamChunk {
    TextDelta(String),
    ToolCallStarted {
        id: String,
        name: String,
    },
    ToolCallDelta {
        id: String,
        arguments_delta: String,
    },
    Usage(TokenUsage),
    Done {
        finish_reason: String,
    },
}

/// Normalized provider failure taxonomy (`CRAFTORIA-AGENT-RUNTIME-DESIGN.md` Section 9).
#[derive(Debug, Clone, Error)]
pub enum ProviderError {
    #[error("rate limited: {message}")]
    RateLimited {
        retry_after_ms: Option<u64>,
        message: String,
    },
    #[error("provider timeout: {0}")]
    Timeout(String),
    #[error("provider server error ({status}): {message}")]
    ServerError { status: u16, message: String },
    #[error("provider transport error: {0}")]
    TransportError(String),
    #[error("provider authentication failed: {0}")]
    AuthInvalid(String),
    #[error("invalid provider request: {0}")]
    InvalidRequest(String),
    #[error("context window exceeded: {0}")]
    ContextExceeded(String),
    #[error("model capability mismatch: {0}")]
    CapabilityMismatch(String),
    #[error("provider unavailable: {0}")]
    Unavailable(String),
}

impl ProviderError {
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. }
                | Self::Timeout(_)
                | Self::ServerError { .. }
                | Self::TransportError(_)
        )
    }

    pub fn is_fallback_eligible(&self) -> bool {
        self.is_retryable() || matches!(self, Self::Unavailable(_))
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_ms, .. } => *retry_after_ms,
            _ => None,
        }
    }
}
