use crate::core::error::Result;
use crate::core::types::{MessageRole, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::security::redaction::SecretRedactor;

pub use crate::agent::history::repository::{AppendMessageRow, MessageRecord, MessageRepository};

#[derive(Debug, Clone)]
pub struct AppendMessageInput {
    pub message_id: Option<String>,
    pub session_id: String,
    pub task_id: Option<String>,
    pub role: MessageRole,
    pub content: String,
    pub attachments_json: Option<serde_json::Value>,
    pub metadata_json: Option<serde_json::Value>,
    pub correlation_id: String,
}

/// Application service for Conversation History (`A10`), enforcing `I4` secret redaction
/// and offline SQLite retrieval (`AC-A10-001`).
#[derive(Clone)]
pub struct ConversationHistoryService {
    repo: MessageRepository,
    events: EventBus,
    redactor: SecretRedactor,
}

impl ConversationHistoryService {
    pub fn new(repo: MessageRepository, events: EventBus, redactor: SecretRedactor) -> Self {
        Self {
            repo,
            events,
            redactor,
        }
    }

    pub async fn append(&self, input: AppendMessageInput) -> Result<MessageRecord> {
        let scrubbed_content = self.redactor.redact_str(&input.content);
        let scrubbed_meta = input
            .metadata_json
            .as_ref()
            .map(|v| self.redactor.redact_json(v));
        let scrubbed_att = input
            .attachments_json
            .as_ref()
            .map(|v| self.redactor.redact_json(v));

        let msg = self
            .repo
            .append(AppendMessageRow {
                message_id: input.message_id,
                session_id: &input.session_id,
                task_id: input.task_id.as_deref(),
                role: input.role,
                content_redacted: &scrubbed_content,
                attachments_json: scrubbed_att.as_ref(),
                metadata_json: scrubbed_meta.as_ref(),
            })
            .await?;

        self.events.publish(EventEnvelope::new(
            "conversation.message_added",
            "session-svc",
            SourceDomain::Agent,
            msg.session_id.clone(),
            input.correlation_id,
            None,
            serde_json::json!({
                "message_id": msg.id,
                "session_id": msg.session_id,
                "task_id": msg.task_id,
                "seq_no": msg.seq_no,
                "role": msg.role.as_str(),
            }),
        ));

        Ok(msg)
    }

    pub async fn list_messages(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<MessageRecord>, Option<i64>)> {
        let (mut items, cursor) = self
            .repo
            .list_paginated(session_id, after_seq, limit)
            .await?;
        for item in &mut items {
            item.content_redacted = self.redactor.redact_str(&item.content_redacted);
        }
        Ok((items, cursor))
    }

    pub async fn list_uncompacted(
        &self,
        session_id: &str,
        compacted_until_msg_id: Option<&str>,
    ) -> Result<Vec<MessageRecord>> {
        self.repo
            .list_uncompacted(session_id, compacted_until_msg_id)
            .await
    }
}
