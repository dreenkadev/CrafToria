use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::core::CraftoriaError;

/// Authoritative memory isolation scopes (`B2`–`B4`, `DATABASE-SCHEMA` L754).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScopeType {
    User,
    Project,
    Agent,
    Session,
}

impl MemoryScopeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
            Self::Agent => "agent",
            Self::Session => "session",
        }
    }
}

impl fmt::Display for MemoryScopeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryScopeType {
    type Err = CraftoriaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "user" => Ok(Self::User),
            "project" => Ok(Self::Project),
            "agent" => Ok(Self::Agent),
            "session" => Ok(Self::Session),
            other => Err(CraftoriaError::BadRequest {
                code: "INVALID_MEMORY_SCOPE",
                message: format!(
                    "Unsupported memory scope_type '{other}'; expected user, project, agent, or session."
                ),
            }),
        }
    }
}

/// Qualified scope key `(scope_type, scope_id)` enforcing `B6` isolation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MemoryScope {
    pub scope_type: MemoryScopeType,
    pub scope_id: String,
}

impl MemoryScope {
    pub fn new(scope_type: MemoryScopeType, scope_id: impl Into<String>) -> Self {
        Self {
            scope_type,
            scope_id: scope_id.into(),
        }
    }

    pub fn user(user_id: impl Into<String>) -> Self {
        Self::new(MemoryScopeType::User, user_id)
    }

    pub fn project(workspace_id: impl Into<String>) -> Self {
        Self::new(MemoryScopeType::Project, workspace_id)
    }

    pub fn agent(agent_id: impl Into<String>) -> Self {
        Self::new(MemoryScopeType::Agent, agent_id)
    }

    pub fn session(session_id: impl Into<String>) -> Self {
        Self::new(MemoryScopeType::Session, session_id)
    }

    pub fn validate(&self) -> Result<(), CraftoriaError> {
        let trimmed = self.scope_id.trim();
        if trimmed.is_empty() {
            return Err(CraftoriaError::BadRequest {
                code: "MISSING_SCOPE_ID",
                message: "scope_id is required and cannot be empty.".to_owned(),
            });
        }
        if trimmed.len() > 128 || trimmed.chars().any(|c| c.is_control()) {
            return Err(CraftoriaError::BadRequest {
                code: "INVALID_SCOPE_ID",
                message: "scope_id must be <= 128 non-control characters.".to_owned(),
            });
        }
        Ok(())
    }
}

/// Provenance & trust classification preventing untrusted inputs from poisoning
/// curated instructions (`B1`, `B4`, `I10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTrustLevel {
    #[default]
    UserCurated,
    AgentExtracted,
    UntrustedExternal,
}

impl MemoryTrustLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::UserCurated => "user_curated",
            Self::AgentExtracted => "agent_extracted",
            Self::UntrustedExternal => "untrusted_external",
        }
    }
}

impl FromStr for MemoryTrustLevel {
    type Err = CraftoriaError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "user_curated" => Ok(Self::UserCurated),
            "agent_extracted" => Ok(Self::AgentExtracted),
            "untrusted_external" => Ok(Self::UntrustedExternal),
            other => Err(CraftoriaError::Storage(format!(
                "invalid memory trust_level in database: {other}"
            ))),
        }
    }
}

/// Secret handling mode when storing or updating memory (`I4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretHandlingPolicy {
    /// Scrubs detected secrets with `[REDACTED]` before persistence (`I4` default).
    #[default]
    Redact,
    /// Rejects the write with `422 SECRET_DETECTED` if any secret pattern matches.
    Reject,
}

/// How multi-term FTS5 queries combine tokens (`B5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMatchMode {
    /// Requires all search keywords to match (precise Dashboard / explicit query).
    #[default]
    AllTerms,
    /// Matches any extracted non-stopword keyword and ranks by BM25 (runtime prompt lookup).
    AnyTermRanked,
}

/// Persistent memory entity mapped from `memories` (`DATABASE-SCHEMA` L752 + `0002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub scope_type: MemoryScopeType,
    pub scope_id: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub expires_at: Option<String>,
    pub superseded_by: Option<String>,
    pub trust_level: MemoryTrustLevel,
    pub created_by_agent_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct CreateMemoryInput {
    pub scope: MemoryScope,
    pub content: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub expires_at: Option<String>,
    pub trust_level: MemoryTrustLevel,
    pub deduplicate: bool,
    pub supersedes_memory_id: Option<String>,
    pub secret_policy: SecretHandlingPolicy,
}

impl CreateMemoryInput {
    pub fn new(scope: MemoryScope, content: impl Into<String>) -> Self {
        Self {
            scope,
            content: content.into(),
            tags: Vec::new(),
            source_session_id: None,
            expires_at: None,
            trust_level: MemoryTrustLevel::UserCurated,
            deduplicate: true,
            supersedes_memory_id: None,
            secret_policy: SecretHandlingPolicy::Redact,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryWriteOutcome {
    pub memory: MemoryRecord,
    pub created: bool,
    pub deduplicated: bool,
    pub redacted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateMemoryInput {
    pub content: Option<String>,
    pub tags: Option<Vec<String>>,
    pub expires_at: Option<Option<String>>,
    pub superseded_by: Option<Option<String>>,
    pub secret_policy: SecretHandlingPolicy,
}

#[derive(Debug, Clone)]
pub struct MemorySearchQuery {
    pub scope: MemoryScope,
    pub q: Option<String>,
    pub tags: Vec<String>,
    pub match_mode: SearchMatchMode,
    pub include_expired: bool,
    pub include_superseded: bool,
    pub include_untrusted: bool,
    pub cursor: Option<String>,
    pub limit: usize,
}

impl MemorySearchQuery {
    pub fn for_scope(scope: MemoryScope) -> Self {
        Self {
            scope,
            q: None,
            tags: Vec::new(),
            match_mode: SearchMatchMode::AllTerms,
            include_expired: false,
            include_superseded: false,
            include_untrusted: false,
            cursor: None,
            limit: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryHit {
    pub memory: MemoryRecord,
    pub relevance_score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryPage {
    pub items: Vec<MemoryHit>,
    pub next_cursor: Option<String>,
}

/// Request contract consumed by Category A (`A4` Context Management) to gather
/// relevant memories across permitted scopes at turn start.
#[derive(Debug, Clone)]
pub struct RuntimeMemoryContextRequest {
    pub user_id: Option<String>,
    pub workspace_id: Option<String>,
    pub agent_id: String,
    pub session_id: Option<String>,
    pub query: Option<String>,
    pub max_results_per_scope: usize,
    pub include_untrusted: bool,
}

impl RuntimeMemoryContextRequest {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            user_id: Some("default".to_owned()),
            workspace_id: None,
            agent_id: agent_id.into(),
            session_id: None,
            query: None,
            max_results_per_scope: 8,
            include_untrusted: false,
        }
    }
}

/// Precedence order ensuring `FR-B2-002`: Project rules take precedence over
/// conflicting User style preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPrecedenceTier {
    Project,
    Agent,
    Session,
    User,
}

/// Scoped retrieval bundle returned to Category A (`A4` Context Management).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScopedMemoryBundle {
    pub project_memories: Vec<MemoryHit>,
    pub agent_memories: Vec<MemoryHit>,
    pub session_memories: Vec<MemoryHit>,
    pub user_memories: Vec<MemoryHit>,
}

impl ScopedMemoryBundle {
    /// Iterates retrieved memories in authoritative precedence order:
    /// `Project` (`B3`) -> `Agent` -> `Session` (`B4`) -> `User` (`B2`).
    pub fn precedence_ordered(&self) -> Vec<(MemoryPrecedenceTier, &MemoryHit)> {
        let mut ordered = Vec::with_capacity(
            self.project_memories.len()
                + self.agent_memories.len()
                + self.session_memories.len()
                + self.user_memories.len(),
        );
        for hit in &self.project_memories {
            ordered.push((MemoryPrecedenceTier::Project, hit));
        }
        for hit in &self.agent_memories {
            ordered.push((MemoryPrecedenceTier::Agent, hit));
        }
        for hit in &self.session_memories {
            ordered.push((MemoryPrecedenceTier::Session, hit));
        }
        for hit in &self.user_memories {
            ordered.push((MemoryPrecedenceTier::User, hit));
        }
        ordered
    }

    pub fn is_empty(&self) -> bool {
        self.project_memories.is_empty()
            && self.agent_memories.is_empty()
            && self.session_memories.is_empty()
            && self.user_memories.is_empty()
    }
}

/// Explicit promotion request moving a `B4` Session memory into `B2` User or `B3` Project memory.
#[derive(Debug, Clone)]
pub struct PromoteSessionMemoryInput {
    pub session_memory_id: String,
    pub target_scope: MemoryScope,
    pub edited_content: Option<String>,
    pub additional_tags: Vec<String>,
    pub secret_policy: SecretHandlingPolicy,
}
