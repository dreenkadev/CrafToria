use serde::{Deserialize, Serialize};

use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;

/// Canonical internal EventEnvelope (`CRAFTORIA-API-CONTRACT.md` Section 17).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub event_id: String,
    pub event_type: String,
    pub event_version: u32,
    pub occurred_at: String,
    pub producer: String,
    pub source_domain: SourceDomain,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub aggregate_id: String,
    pub payload: serde_json::Value,
}

impl EventEnvelope {
    pub fn new(
        event_type: impl Into<String>,
        producer: impl Into<String>,
        source_domain: SourceDomain,
        aggregate_id: impl Into<String>,
        correlation_id: impl Into<String>,
        causation_id: Option<String>,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            event_id: format!("evt_{}", new_id()),
            event_type: event_type.into(),
            event_version: 1,
            occurred_at: now_utc_iso(),
            producer: producer.into(),
            source_domain,
            correlation_id: correlation_id.into(),
            causation_id,
            aggregate_id: aggregate_id.into(),
            payload,
        }
    }
}

/// Real-time model response streaming frames (`A8`, `CRAFTORIA-API-CONTRACT.md` Section 14).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload")]
pub enum StreamFrame {
    #[serde(rename = "stream.started")]
    Started {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        model_id: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.text_delta")]
    TextDelta {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        delta: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.tool_call_started")]
    ToolCallStarted {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        call_id: String,
        tool_name: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.tool_call_delta")]
    ToolCallDelta {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        call_id: String,
        arguments_delta: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.completed")]
    Completed {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        finish_reason: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.error")]
    Error {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        code: String,
        message: String,
        correlation_id: String,
    },
    #[serde(rename = "stream.cancelled")]
    Cancelled {
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        code: String,
        message: String,
        correlation_id: String,
    },
}

impl StreamFrame {
    pub fn event_name(&self) -> &'static str {
        match self {
            Self::Started { .. } => "stream.started",
            Self::TextDelta { .. } => "stream.text_delta",
            Self::ToolCallStarted { .. } => "stream.tool_call_started",
            Self::ToolCallDelta { .. } => "stream.tool_call_delta",
            Self::Completed { .. } => "stream.completed",
            Self::Error { .. } => "stream.error",
            Self::Cancelled { .. } => "stream.cancelled",
        }
    }

    pub fn correlation_id(&self) -> &str {
        match self {
            Self::Started { correlation_id, .. }
            | Self::TextDelta { correlation_id, .. }
            | Self::ToolCallStarted { correlation_id, .. }
            | Self::ToolCallDelta { correlation_id, .. }
            | Self::Completed { correlation_id, .. }
            | Self::Error { correlation_id, .. }
            | Self::Cancelled { correlation_id, .. } => correlation_id,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::Started { session_id, .. }
            | Self::TextDelta { session_id, .. }
            | Self::ToolCallStarted { session_id, .. }
            | Self::ToolCallDelta { session_id, .. }
            | Self::Completed { session_id, .. }
            | Self::Error { session_id, .. }
            | Self::Cancelled { session_id, .. } => session_id.as_deref(),
        }
    }
}
