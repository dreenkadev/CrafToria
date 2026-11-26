use std::sync::Arc;

use tracing::{info, warn};

use crate::agent::context::tokens::{estimate_message_tokens, truncate_text_to_tokens};
use crate::agent::history::ConversationHistoryService;
use crate::agent::session::SessionService;
use crate::contracts::{MemoryPort, SessionMemoryNote};
use crate::core::error::Result;
use crate::core::types::MessageRole;
use crate::providers::{
    ModelFallbackExecutor, NormalizedChatRequest, ProviderMessage, RequiredCapabilities,
};
use crate::security::redaction::SecretRedactor;

#[derive(Debug, Clone)]
pub struct CompactionOutcome {
    pub compacted: bool,
    pub summarized_messages: usize,
    pub compacted_until_msg_id: Option<String>,
    pub used_fallback_truncation: bool,
    pub summary: String,
}

/// Summarizes older conversation turns into `sessions.compaction_summary` when
/// context usage approaches the model limit (`A5`), keeping raw `messages` intact (`FR-A5-002`).
#[derive(Clone)]
pub struct ContextCompactor {
    sessions: SessionService,
    history: ConversationHistoryService,
    providers: ModelFallbackExecutor,
    memory: Arc<dyn MemoryPort>,
    redactor: SecretRedactor,
    protected_recent_messages: usize,
}

impl ContextCompactor {
    pub fn new(
        sessions: SessionService,
        history: ConversationHistoryService,
        providers: ModelFallbackExecutor,
        memory: Arc<dyn MemoryPort>,
        redactor: SecretRedactor,
        protected_recent_messages: usize,
    ) -> Self {
        Self {
            sessions,
            history,
            providers,
            memory,
            redactor,
            protected_recent_messages: protected_recent_messages.max(2),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn compact_session(
        &self,
        session_id: &str,
        task_id: Option<&str>,
        agent_id: &str,
        workspace_id: Option<&str>,
        correlation_id: &str,
        preferred_model_id: Option<&str>,
        role_model_id: Option<&str>,
        active_goal_or_constraints: Option<&str>,
        summary_max_tokens: usize,
    ) -> Result<CompactionOutcome> {
        let session = self.sessions.get(session_id).await?;
        let uncompacted = self
            .history
            .list_uncompacted(session_id, session.compacted_until_msg_id.as_deref())
            .await?;

        if uncompacted.len() <= self.protected_recent_messages {
            return Ok(CompactionOutcome {
                compacted: false,
                summarized_messages: 0,
                compacted_until_msg_id: session.compacted_until_msg_id,
                used_fallback_truncation: false,
                summary: session.compaction_summary.unwrap_or_default(),
            });
        }

        let split_at = uncompacted.len() - self.protected_recent_messages;
        let to_summarize = &uncompacted[..split_at];
        let until_msg_id = to_summarize
            .last()
            .map(|m| m.id.clone())
            .expect("to_summarize non-empty");

        let transcript = to_summarize
            .iter()
            .map(|m| format!("[{} #{}] {}", m.role.as_str(), m.seq_no, m.content_redacted))
            .collect::<Vec<_>>()
            .join("\n");

        let prior_summary = session.compaction_summary.as_deref().unwrap_or("");
        let constraints_note = active_goal_or_constraints.unwrap_or("None");

        let compaction_prompt = format!(
            "Summarize the conversation turns below into a concise factual state block.\n\
             Preserve: key user goals, decisions, constraints, file paths/IDs mentioned, and unresolved items.\n\
             Active task constraints: {constraints_note}\n\
             Prior compaction summary:\n{prior_summary}\n\n\
             Turns to compact:\n{transcript}"
        );

        let req = NormalizedChatRequest {
            model_name: String::new(),
            messages: vec![
                ProviderMessage {
                    role: MessageRole::System,
                    content: "You are a precise conversation compaction summarizer. Output concise bullet points only.".to_string(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                },
                ProviderMessage {
                    role: MessageRole::User,
                    content: compaction_prompt,
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                },
            ],
            tools: Vec::new(),
            temperature: Some(0.1),
            max_tokens: Some(summary_max_tokens.clamp(128, 1024) as u32),
            stream: false,
        };

        let (raw_summary, used_fallback) = match self
            .providers
            .execute_with_fallback(
                task_id,
                Some(session_id),
                Some(agent_id),
                workspace_id,
                correlation_id,
                preferred_model_id,
                preferred_model_id,
                role_model_id,
                &RequiredCapabilities::default(),
                req,
                None,
            )
            .await
        {
            Ok(res) if !res.response.content.trim().is_empty() => (res.response.content, false),
            Ok(_) | Err(_) => {
                // Deterministic sliding-window extractive fallback (`FEATURE-SPECS` A5 Section 11).
                warn!(
                    session_id = %session_id,
                    "provider compaction unavailable; falling back to deterministic extractive summary"
                );
                let fallback = deterministic_extractive_summary(
                    prior_summary,
                    to_summarize,
                    summary_max_tokens,
                );
                (fallback, true)
            }
        };

        let scrubbed_summary = self.redactor.redact_str(&raw_summary);
        let (bounded_summary, _) = truncate_text_to_tokens(&scrubbed_summary, summary_max_tokens);

        // Persist compaction metadata ONLY on `sessions`; raw `messages` rows remain untouched.
        self.sessions
            .update_compaction(session_id, &bounded_summary, &until_msg_id)
            .await?;

        // Best-effort session note to Category B (`B4`); failures never break compaction.
        let _ = self
            .memory
            .record_session_note(SessionMemoryNote {
                session_id: session_id.to_string(),
                content: bounded_summary.clone(),
                tags: vec!["compaction_summary".to_string()],
                expires_at: None,
            })
            .await;

        info!(
            session_id = %session_id,
            summarized = to_summarize.len(),
            until_msg_id = %until_msg_id,
            used_fallback = used_fallback,
            "A5 session context compacted"
        );

        Ok(CompactionOutcome {
            compacted: true,
            summarized_messages: to_summarize.len(),
            compacted_until_msg_id: Some(until_msg_id),
            used_fallback_truncation: used_fallback,
            summary: bounded_summary,
        })
    }

    pub fn estimate_history_tokens(messages: &[ProviderMessage]) -> usize {
        messages.iter().map(estimate_message_tokens).sum()
    }
}

fn deterministic_extractive_summary(
    prior_summary: &str,
    turns: &[crate::agent::history::MessageRecord],
    max_tokens: usize,
) -> String {
    let mut lines = Vec::new();
    if !prior_summary.trim().is_empty() {
        lines.push(format!("Prior summary: {}", prior_summary.trim()));
    }
    for m in turns {
        let compact: String = m
            .content_redacted
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let snippet: String = compact.chars().take(160).collect();
        lines.push(format!("- [{} #{}] {}", m.role.as_str(), m.seq_no, snippet));
    }
    let joined = lines.join("\n");
    truncate_text_to_tokens(&joined, max_tokens).0
}
