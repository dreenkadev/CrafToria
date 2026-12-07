use async_trait::async_trait;
use sha2::{Digest, Sha256};

use crate::core::{CraftoriaError, SourceDomain, new_uuid, now_utc_rfc3339};
use crate::events::{EventBus, EventEnvelope};
use crate::security::{ActorIdentity, CallerContext, SecretRedactor};
use crate::storage::SqliteStorage;

use super::curation::{
    apply_secret_policy, compute_content_hash, normalize_content, normalize_tags,
    validate_optional_expires_at,
};
use super::model::{
    CreateMemoryInput, MemoryPage, MemoryRecord, MemoryScope, MemoryScopeType, MemorySearchQuery,
    MemoryTrustLevel, MemoryWriteOutcome, PromoteSessionMemoryInput, RuntimeMemoryContextRequest,
    ScopedMemoryBundle, SearchMatchMode, SecretHandlingPolicy, UpdateMemoryInput,
};
use super::policy::MemoryPolicy;
use super::repository::{MemoryRepository, PersistNewMemory, PersistUpdateMemory};
use super::search::NormalizedSearchQuery;

/// Documented integration port consumed by Category A (`agent/` runtime & `A4` Context Management).
///
/// Category A interacts with the Memory System exclusively through this trait,
/// preserving strict domain boundaries without sharing SQLite query logic.
#[async_trait]
pub trait MemoryRuntimePort: Send + Sync {
    /// Retrieves relevant memories across permitted scopes (`Project` -> `Agent` -> `Session` -> `User`)
    /// for prompt assembly (`A4`), enforcing strict workspace/session/agent isolation.
    async fn retrieve_for_context(
        &self,
        caller: &CallerContext,
        request: RuntimeMemoryContextRequest,
    ) -> Result<ScopedMemoryBundle, CraftoriaError>;

    /// Best-effort context retrieval matching `AGENT-RUNTIME-DESIGN.md` Section 4:
    /// transient storage read errors degrade gracefully to empty scope results,
    /// whereas authorization/isolation violations (`Forbidden` / `BadRequest`) still fail closed.
    async fn retrieve_for_context_best_effort(
        &self,
        caller: &CallerContext,
        request: RuntimeMemoryContextRequest,
    ) -> Result<ScopedMemoryBundle, CraftoriaError>;

    /// Validates, scrubs secrets (`I4`), deduplicates, and persists a memory record (`B1`–`B4`, `B6`).
    async fn store_memory(
        &self,
        caller: &CallerContext,
        input: CreateMemoryInput,
    ) -> Result<MemoryWriteOutcome, CraftoriaError>;

    /// Updates an existing memory's content, tags, expiration, or supersession (`B6`).
    async fn update_memory(
        &self,
        caller: &CallerContext,
        memory_id: &str,
        input: UpdateMemoryInput,
    ) -> Result<MemoryRecord, CraftoriaError>;

    /// Deletes a memory record after enforcing scope & subagent ownership policy (`B6`).
    async fn delete_memory(
        &self,
        caller: &CallerContext,
        memory_id: &str,
    ) -> Result<(), CraftoriaError>;

    /// Executes a scoped keyword/tag/recency search (`B5`).
    async fn search_scoped(
        &self,
        caller: &CallerContext,
        query: MemorySearchQuery,
    ) -> Result<MemoryPage, CraftoriaError>;

    /// Explicitly promotes a `B4` Session memory into persistent `B2` User or `B3` Project memory.
    async fn promote_session_memory(
        &self,
        caller: &CallerContext,
        input: PromoteSessionMemoryInput,
    ) -> Result<MemoryWriteOutcome, CraftoriaError>;

    /// Bulk-deletes all memories within a scope (owner/system maintenance only).
    async fn cleanup_scope(
        &self,
        caller: &CallerContext,
        scope: &MemoryScope,
    ) -> Result<u64, CraftoriaError>;

    /// Purges expired memories across scopes (system/owner maintenance).
    async fn purge_expired(&self, caller: &CallerContext) -> Result<u64, CraftoriaError>;
}

#[derive(Debug, Clone)]
pub struct MemoryServiceConfig {
    /// When true, `scope_type = project` writes verify the target `workspace_id` exists in `workspaces`.
    pub require_existing_workspace: bool,
    pub default_search_limit: usize,
    pub max_search_limit: usize,
}

impl Default for MemoryServiceConfig {
    fn default() -> Self {
        Self {
            require_existing_workspace: false,
            default_search_limit: 50,
            max_search_limit: 100,
        }
    }
}

/// Primary application service owning Craftoria Category B (`B1`–`B6`).
#[derive(Debug, Clone)]
pub struct MemoryService {
    repo: MemoryRepository,
    redactor: SecretRedactor,
    event_bus: EventBus,
    config: MemoryServiceConfig,
}

impl MemoryService {
    pub fn new(
        storage: SqliteStorage,
        redactor: SecretRedactor,
        event_bus: EventBus,
        config: MemoryServiceConfig,
    ) -> Self {
        Self {
            repo: MemoryRepository::new(storage),
            redactor,
            event_bus,
            config,
        }
    }

    pub fn with_defaults(storage: SqliteStorage) -> Self {
        Self::new(
            storage,
            SecretRedactor::new(),
            EventBus::default(),
            MemoryServiceConfig::default(),
        )
    }

    pub fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    pub fn redactor(&self) -> &SecretRedactor {
        &self.redactor
    }

    pub async fn get_memory(
        &self,
        caller: &CallerContext,
        memory_id: &str,
    ) -> Result<MemoryRecord, CraftoriaError> {
        let record =
            self.repo
                .find_by_id(memory_id)
                .await?
                .ok_or_else(|| CraftoriaError::NotFound {
                    code: "MEMORY_NOT_FOUND",
                    message: "The requested memory does not exist.".to_owned(),
                })?;

        let scope = MemoryScope::new(record.scope_type, record.scope_id.clone());
        MemoryPolicy::authorize_read_scope(caller, &scope)?;
        Ok(record)
    }

    pub async fn create_memory_with_idempotency(
        &self,
        caller: &CallerContext,
        input: CreateMemoryInput,
        idempotency_key: Option<&str>,
    ) -> Result<MemoryWriteOutcome, CraftoriaError> {
        let is_supersede = input.supersedes_memory_id.is_some();
        MemoryPolicy::authorize_write_scope(caller, &input.scope, input.trust_level, is_supersede)?;

        if let Some(target_id) = input.supersedes_memory_id.as_deref()
            && let Some(target) = self.repo.find_by_id(target_id).await?
        {
            MemoryPolicy::authorize_modify_record(caller, &target)?;
        }

        if self.config.require_existing_workspace
            && input.scope.scope_type == MemoryScopeType::Project
            && !self.repo.workspace_exists(&input.scope.scope_id).await?
        {
            return Err(CraftoriaError::NotFound {
                code: "WORKSPACE_NOT_FOUND",
                message: format!("Workspace '{}' does not exist.", input.scope.scope_id),
            });
        }

        let normalized = normalize_content(&input.content)?;
        let raw_tags = normalize_tags(&input.tags)?;
        let mut tags = Vec::with_capacity(raw_tags.len());
        let mut tags_redacted = false;
        for tag in raw_tags {
            let (scrubbed_tag, redacted) =
                apply_secret_policy(&self.redactor, &tag, SecretHandlingPolicy::Redact)?;
            if redacted {
                tags_redacted = true;
            }
            tags.push(scrubbed_tag);
        }
        let expires_at = validate_optional_expires_at(input.expires_at.as_deref())?;
        let (content_redacted, content_was_redacted) =
            apply_secret_policy(&self.redactor, &normalized, input.secret_policy)?;
        let was_redacted = content_was_redacted || tags_redacted;

        let effective_trust_level = if caller.untrusted_origin {
            MemoryTrustLevel::UntrustedExternal
        } else {
            input.trust_level
        };

        if was_redacted {
            tracing::warn!(
                correlation_id = %caller.correlation_id,
                scope_type = %input.scope.scope_type,
                scope_id = %input.scope.scope_id,
                "I4 secret filter scrubbed sensitive material before storing memory"
            );
        }

        let content_hash = compute_content_hash(&content_redacted);
        let created_by_agent_id = match &caller.actor {
            ActorIdentity::Agent { agent_id, .. } => Some(agent_id.clone()),
            _ => None,
        };

        let idem_pair = match idempotency_key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => {
                if key.len() > 128 {
                    return Err(CraftoriaError::BadRequest {
                        code: "INVALID_IDEMPOTENCY_KEY",
                        message: "Idempotency-Key must be <= 128 characters.".to_owned(),
                    });
                }
                let req_hash = compute_request_hash(
                    &input.scope,
                    &content_redacted,
                    &tags,
                    input.source_session_id.as_deref(),
                    expires_at.as_deref(),
                    input.supersedes_memory_id.as_deref(),
                );
                Some((key.to_owned(), req_hash))
            }
            None => None,
        };

        let is_supersede = input.supersedes_memory_id.is_some();
        let persist = self
            .repo
            .insert_memory(PersistNewMemory {
                scope: input.scope,
                content_redacted,
                content_hash,
                tags,
                source_session_id: input.source_session_id,
                expires_at,
                trust_level: effective_trust_level,
                created_by_agent_id,
                deduplicate: input.deduplicate,
                supersedes_memory_id: input.supersedes_memory_id,
                idempotency_key: idem_pair,
            })
            .await?;

        if persist.created {
            let action = if is_supersede {
                "superseded"
            } else {
                "created"
            };
            self.emit_memory_updated(caller, &persist.memory, action);
        }

        Ok(MemoryWriteOutcome {
            memory: persist.memory,
            created: persist.created,
            deduplicated: persist.deduplicated,
            redacted: was_redacted,
        })
    }

    async fn query_single_scope_for_context(
        &self,
        caller: &CallerContext,
        scope: MemoryScope,
        query: Option<&str>,
        limit: usize,
        include_untrusted: bool,
    ) -> Result<Vec<super::model::MemoryHit>, CraftoriaError> {
        MemoryPolicy::authorize_read_scope(caller, &scope)?;
        let search = MemorySearchQuery {
            scope,
            q: query.map(str::to_owned),
            tags: Vec::new(),
            match_mode: SearchMatchMode::AnyTermRanked,
            include_expired: false,
            include_superseded: false,
            include_untrusted,
            cursor: None,
            limit: limit.clamp(1, self.config.max_search_limit),
        };
        let normalized = NormalizedSearchQuery::from_raw(
            search,
            self.config.default_search_limit,
            self.config.max_search_limit,
        )?;
        let page = self.repo.query_memories(&normalized).await?;
        Ok(page.items)
    }

    fn emit_memory_updated(&self, caller: &CallerContext, memory: &MemoryRecord, action: &str) {
        // `API-CONTRACT` L2067: Session scope (`B4`) stays isolated internally and is not
        // broadcast externally over the global memory.updated WS stream.
        if memory.scope_type == MemoryScopeType::Session {
            return;
        }

        let envelope = EventEnvelope::new(
            "memory.updated",
            "memory-svc",
            SourceDomain::Infra,
            memory.scope_id.clone(),
            caller.correlation_id.clone(),
            caller.request_id.clone(),
            serde_json::json!({
                "memory_id": memory.id,
                "scope_type": memory.scope_type,
                "scope_id": memory.scope_id,
                "action": action,
                "updated_at": memory.updated_at,
            }),
        );
        self.event_bus.publish(envelope);
    }
}

#[async_trait]
impl MemoryRuntimePort for MemoryService {
    async fn retrieve_for_context(
        &self,
        caller: &CallerContext,
        request: RuntimeMemoryContextRequest,
    ) -> Result<ScopedMemoryBundle, CraftoriaError> {
        let limit = request
            .max_results_per_scope
            .clamp(1, self.config.max_search_limit);
        let q = request
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut bundle = ScopedMemoryBundle::default();

        // 1. Project Memory (`B3`) — skipped cleanly when session has no workspace (`FR-B3`).
        if let Some(ref workspace_id) = request.workspace_id {
            bundle.project_memories = self
                .query_single_scope_for_context(
                    caller,
                    MemoryScope::project(workspace_id.clone()),
                    q,
                    limit,
                    request.include_untrusted,
                )
                .await?;
        }

        // 2. Agent Memory (`E3`)
        bundle.agent_memories = self
            .query_single_scope_for_context(
                caller,
                MemoryScope::agent(request.agent_id.clone()),
                q,
                limit,
                request.include_untrusted,
            )
            .await?;

        // 3. Session Memory (`B4`)
        if let Some(ref session_id) = request.session_id {
            bundle.session_memories = self
                .query_single_scope_for_context(
                    caller,
                    MemoryScope::session(session_id.clone()),
                    q,
                    limit,
                    request.include_untrusted,
                )
                .await?;
        }

        // 4. User Memory (`B2`)
        if let Some(ref user_id) = request.user_id {
            bundle.user_memories = self
                .query_single_scope_for_context(
                    caller,
                    MemoryScope::user(user_id.clone()),
                    q,
                    limit,
                    request.include_untrusted,
                )
                .await?;
        }

        Ok(bundle)
    }

    async fn retrieve_for_context_best_effort(
        &self,
        caller: &CallerContext,
        request: RuntimeMemoryContextRequest,
    ) -> Result<ScopedMemoryBundle, CraftoriaError> {
        // Policy/isolation checks MUST still fail closed before any storage fallback.
        if let Some(ref ws_id) = request.workspace_id {
            MemoryPolicy::authorize_read_scope(caller, &MemoryScope::project(ws_id.clone()))?;
        }
        MemoryPolicy::authorize_read_scope(caller, &MemoryScope::agent(request.agent_id.clone()))?;
        if let Some(ref sid) = request.session_id {
            MemoryPolicy::authorize_read_scope(caller, &MemoryScope::session(sid.clone()))?;
        }
        if let Some(ref uid) = request.user_id {
            MemoryPolicy::authorize_read_scope(caller, &MemoryScope::user(uid.clone()))?;
        }

        match self.retrieve_for_context(caller, request).await {
            Ok(bundle) => Ok(bundle),
            Err(ref err @ (CraftoriaError::Storage(_) | CraftoriaError::Database(_))) => {
                tracing::warn!(
                    correlation_id = %caller.correlation_id,
                    error = %err,
                    "memory retrieval degraded gracefully due to storage read error"
                );
                Ok(ScopedMemoryBundle::default())
            }
            Err(other) => Err(other),
        }
    }

    async fn store_memory(
        &self,
        caller: &CallerContext,
        input: CreateMemoryInput,
    ) -> Result<MemoryWriteOutcome, CraftoriaError> {
        self.create_memory_with_idempotency(caller, input, None)
            .await
    }

    async fn update_memory(
        &self,
        caller: &CallerContext,
        memory_id: &str,
        input: UpdateMemoryInput,
    ) -> Result<MemoryRecord, CraftoriaError> {
        let existing =
            self.repo
                .find_by_id(memory_id)
                .await?
                .ok_or_else(|| CraftoriaError::NotFound {
                    code: "MEMORY_NOT_FOUND",
                    message: "The requested memory does not exist.".to_owned(),
                })?;

        MemoryPolicy::authorize_modify_record(caller, &existing)?;

        let (new_content, new_hash) = match input.content {
            Some(raw) => {
                let normalized = normalize_content(&raw)?;
                let (redacted, was_redacted) =
                    apply_secret_policy(&self.redactor, &normalized, input.secret_policy)?;
                if was_redacted {
                    tracing::warn!(
                        correlation_id = %caller.correlation_id,
                        memory_id = %memory_id,
                        "I4 secret filter scrubbed sensitive material during memory update"
                    );
                }
                let hash = compute_content_hash(&redacted);
                (Some(redacted), Some(hash))
            }
            None => (None, None),
        };

        let new_tags = match input.tags {
            Some(ref tags) => {
                let normalized = normalize_tags(tags)?;
                let mut scrubbed_tags = Vec::with_capacity(normalized.len());
                for tag in normalized {
                    let (clean, _) =
                        apply_secret_policy(&self.redactor, &tag, input.secret_policy)?;
                    scrubbed_tags.push(clean);
                }
                Some(scrubbed_tags)
            }
            None => None,
        };

        let new_expires_at = match input.expires_at {
            Some(opt_str) => Some(validate_optional_expires_at(opt_str.as_deref())?),
            None => None,
        };

        let updated = self
            .repo
            .update_memory(PersistUpdateMemory {
                id: memory_id.to_owned(),
                content_redacted: new_content,
                content_hash: new_hash,
                tags: new_tags,
                expires_at: new_expires_at,
                superseded_by: input.superseded_by,
            })
            .await?;

        self.emit_memory_updated(caller, &updated, "updated");
        Ok(updated)
    }

    async fn delete_memory(
        &self,
        caller: &CallerContext,
        memory_id: &str,
    ) -> Result<(), CraftoriaError> {
        let existing =
            self.repo
                .find_by_id(memory_id)
                .await?
                .ok_or_else(|| CraftoriaError::NotFound {
                    code: "MEMORY_NOT_FOUND",
                    message: "The requested memory does not exist.".to_owned(),
                })?;

        MemoryPolicy::authorize_modify_record(caller, &existing)?;
        let deleted = self.repo.delete_memory(memory_id).await?;
        self.emit_memory_updated(caller, &deleted, "deleted");
        Ok(())
    }

    async fn search_scoped(
        &self,
        caller: &CallerContext,
        query: MemorySearchQuery,
    ) -> Result<MemoryPage, CraftoriaError> {
        MemoryPolicy::authorize_read_scope(caller, &query.scope)?;
        let normalized = NormalizedSearchQuery::from_raw(
            query,
            self.config.default_search_limit,
            self.config.max_search_limit,
        )?;
        self.repo.query_memories(&normalized).await
    }

    async fn promote_session_memory(
        &self,
        caller: &CallerContext,
        input: PromoteSessionMemoryInput,
    ) -> Result<MemoryWriteOutcome, CraftoriaError> {
        let source = self
            .repo
            .find_by_id(&input.session_memory_id)
            .await?
            .ok_or_else(|| CraftoriaError::NotFound {
                code: "MEMORY_NOT_FOUND",
                message: "The requested session memory does not exist.".to_owned(),
            })?;

        MemoryPolicy::authorize_promotion(caller, &source, &input.target_scope)?;

        let mut merged_tags = source.tags.clone();
        merged_tags.extend(input.additional_tags);

        let content = input
            .edited_content
            .unwrap_or_else(|| source.content.clone());
        let trust_level = match caller.actor {
            ActorIdentity::Owner { .. } => MemoryTrustLevel::UserCurated,
            _ => MemoryTrustLevel::AgentExtracted,
        };

        let mut create_input = CreateMemoryInput::new(input.target_scope, content);
        create_input.tags = merged_tags;
        create_input.source_session_id = if let Some(sid) = source.source_session_id.clone() {
            Some(sid)
        } else if self.repo.session_exists(&source.scope_id).await? {
            Some(source.scope_id.clone())
        } else {
            None
        };
        create_input.trust_level = trust_level;
        create_input.secret_policy = input.secret_policy;

        let outcome = self.store_memory(caller, create_input).await?;
        tracing::info!(
            correlation_id = %caller.correlation_id,
            source_memory_id = %source.id,
            promoted_memory_id = %outcome.memory.id,
            target_scope_type = %outcome.memory.scope_type,
            target_scope_id = %outcome.memory.scope_id,
            "promoted session memory to persistent scope"
        );
        Ok(outcome)
    }

    async fn cleanup_scope(
        &self,
        caller: &CallerContext,
        scope: &MemoryScope,
    ) -> Result<u64, CraftoriaError> {
        MemoryPolicy::authorize_delete_scope(caller, scope)?;
        let removed = self.repo.delete_by_scope(scope).await?;
        if removed > 0 && scope.scope_type != MemoryScopeType::Session {
            let envelope = EventEnvelope::new(
                "memory.updated",
                "memory-svc",
                SourceDomain::Infra,
                scope.scope_id.clone(),
                caller.correlation_id.clone(),
                caller.request_id.clone(),
                serde_json::json!({
                    "scope_type": scope.scope_type,
                    "scope_id": scope.scope_id,
                    "action": "purged",
                    "deleted_count": removed,
                    "updated_at": now_utc_rfc3339(),
                }),
            );
            self.event_bus.publish(envelope);
        }
        Ok(removed)
    }

    async fn purge_expired(&self, caller: &CallerContext) -> Result<u64, CraftoriaError> {
        match &caller.actor {
            ActorIdentity::System => {}
            ActorIdentity::Owner { .. } if caller.has_api_scope("memories:write") => {}
            _ => {
                return Err(CraftoriaError::Forbidden {
                    code: "INSUFFICIENT_SCOPE",
                    message: "Only owner or system maintenance can purge expired memories."
                        .to_owned(),
                });
            }
        }
        self.repo.purge_expired().await
    }
}

fn compute_request_hash(
    scope: &MemoryScope,
    content_redacted: &str,
    tags: &[String],
    source_session_id: Option<&str>,
    expires_at: Option<&str>,
    supersedes_memory_id: Option<&str>,
) -> String {
    let canonical = serde_json::json!({
        "scope_type": scope.scope_type,
        "scope_id": scope.scope_id,
        "content": content_redacted,
        "tags": tags,
        "source_session_id": source_session_id,
        "expires_at": expires_at,
        "supersedes_memory_id": supersedes_memory_id,
    });
    let bytes = canonical.to_string();
    hex::encode(Sha256::digest(bytes.as_bytes()))
}

/// Ensures correlation/id helper stays reusable in callers.
pub fn new_correlation_id() -> String {
    new_uuid()
}
