use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Error returned by the Category B Memory integration boundary.
#[derive(Debug, Error)]
pub enum MemoryPortError {
    #[error("memory access denied for scope: {0}")]
    ScopeDenied(String),
    #[error("memory backend unavailable: {0}")]
    BackendUnavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScopeType {
    User,
    Project,
    Agent,
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MemoryScope {
    User { user_id: String },
    Project { workspace_id: String },
    Agent { agent_id: String },
    Session { session_id: String },
}

impl MemoryScope {
    pub fn scope_type(&self) -> MemoryScopeType {
        match self {
            Self::User { .. } => MemoryScopeType::User,
            Self::Project { .. } => MemoryScopeType::Project,
            Self::Agent { .. } => MemoryScopeType::Agent,
            Self::Session { .. } => MemoryScopeType::Session,
        }
    }
}

/// Scoped query issued by Category A `ContextManager` (`A4`) to Category B (`B1`–`B6`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryContextQuery {
    pub user_id: String,
    pub agent_id: String,
    pub session_id: String,
    /// When `None`, Category B must NOT return any `Project` memories (`FR-B3-002`).
    pub workspace_id: Option<String>,
    pub query_text: String,
    pub allowed_scopes: Vec<MemoryScopeType>,
    pub limit_per_scope: usize,
    /// True when invoked from an isolated subagent (`E3`).
    pub is_subagent: bool,
}

/// Read-only memory snippet delivered to Category A `ContextManager` (`A4`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySlice {
    pub id: String,
    pub scope: MemoryScope,
    /// Pre-redacted memory content (`I4`).
    pub content: String,
    pub tags: Vec<String>,
    /// If true, `A4` wraps this item in `I10` untrusted delimiters and never treats it as policy.
    pub provenance_untrusted: bool,
    pub updated_at: String,
}

/// Ephemeral session working note written by `A5` compaction or runtime (`B4`).
/// Must remain scoped to `session_id` and never auto-promote to `User`/`Project` (`FR-B4-002`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMemoryNote {
    pub session_id: String,
    pub content: String,
    pub tags: Vec<String>,
    pub expires_at: Option<String>,
}

/// Explicit integration contract owned by Category A and implemented by Category B (`B1`–`B6`).
///
/// Category A never accesses `memories` or `memories_fts` tables directly.
#[async_trait]
pub trait MemoryPort: Send + Sync {
    /// Retrieve scoped, relevant memories for prompt context assembly (`A4`).
    async fn retrieve_for_context(
        &self,
        query: MemoryContextQuery,
    ) -> Result<Vec<MemorySlice>, MemoryPortError>;

    /// Persist a temporary session-scoped working note (`B4`) during `A5` compaction or runtime.
    async fn record_session_note(
        &self,
        note: SessionMemoryNote,
    ) -> Result<(), MemoryPortError>;
}

/// Graceful-degradation adapter used when Category B is not yet wired
/// (`CRAFTORIA-AGENT-RUNTIME-DESIGN.md` Section 4: proceeds without memory).
#[derive(Debug, Default, Clone)]
pub struct NoopMemoryPort;

#[async_trait]
impl MemoryPort for NoopMemoryPort {
    async fn retrieve_for_context(
        &self,
        _query: MemoryContextQuery,
    ) -> Result<Vec<MemorySlice>, MemoryPortError> {
        Ok(Vec::new())
    }

    async fn record_session_note(
        &self,
        _note: SessionMemoryNote,
    ) -> Result<(), MemoryPortError> {
        Ok(())
    }
}
