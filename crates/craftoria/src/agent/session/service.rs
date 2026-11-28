use serde::Deserialize;

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::{SessionStatus, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::security::redaction::SecretRedactor;

pub use crate::agent::session::repository::{SessionRecord, SessionRepository};

#[derive(Debug, Clone, Deserialize)]
pub struct CreateSessionInput {
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateSessionInput {
    pub title: Option<Option<String>>,
    pub workspace_id: Option<Option<String>>,
    pub status: Option<SessionStatus>,
}

/// Application service for Session Management (`A9`).
#[derive(Clone)]
pub struct SessionService {
    repo: SessionRepository,
    events: EventBus,
    redactor: SecretRedactor,
}

impl SessionService {
    pub fn new(repo: SessionRepository, events: EventBus, redactor: SecretRedactor) -> Self {
        Self {
            repo,
            events,
            redactor,
        }
    }

    pub async fn create(
        &self,
        input: CreateSessionInput,
        correlation_id: &str,
    ) -> Result<SessionRecord> {
        let scrubbed_title = input.title.as_deref().map(|t| self.redactor.redact_str(t));
        let session = self
            .repo
            .insert(
                &input.agent_id,
                input.workspace_id.as_deref(),
                scrubbed_title.as_deref(),
            )
            .await?;

        self.events.publish(EventEnvelope::new(
            "session.created",
            "session-svc",
            SourceDomain::Agent,
            session.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "session_id": session.id,
                "agent_id": session.agent_id,
                "workspace_id": session.workspace_id,
                "status": session.status.as_str(),
            }),
        ));

        Ok(session)
    }

    pub async fn get(&self, session_id: &str) -> Result<SessionRecord> {
        self.repo.get(session_id).await?.ok_or_else(|| {
            CraftoriaError::not_found(
                "SESSION_NOT_FOUND",
                format!("session '{session_id}' not found"),
            )
        })
    }

    pub async fn list(
        &self,
        workspace_id: Option<&str>,
        status: Option<SessionStatus>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<SessionRecord>, Option<String>)> {
        self.repo.list(workspace_id, status, cursor, limit).await
    }

    pub async fn update(
        &self,
        session_id: &str,
        input: UpdateSessionInput,
    ) -> Result<SessionRecord> {
        let scrubbed_title = input
            .title
            .map(|opt| opt.map(|t| self.redactor.redact_str(&t)));
        self.repo
            .update(session_id, scrubbed_title, input.workspace_id, input.status)
            .await
    }

    pub async fn update_compaction(
        &self,
        session_id: &str,
        summary: &str,
        compacted_until_msg_id: &str,
    ) -> Result<()> {
        let scrubbed = self.redactor.redact_str(summary);
        self.repo
            .update_compaction_summary(session_id, &scrubbed, compacted_until_msg_id)
            .await
    }

    pub async fn delete(&self, session_id: &str) -> Result<()> {
        self.repo.delete(session_id).await
    }
}
