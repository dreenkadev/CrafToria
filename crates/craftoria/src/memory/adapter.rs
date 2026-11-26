use std::sync::Arc;

use async_trait::async_trait;

use crate::contracts::memory::{
    MemoryContextQuery, MemoryPort, MemoryPortError, MemoryScope as ContractMemoryScope,
    MemoryScopeType as ContractMemoryScopeType, MemorySlice, SessionMemoryNote,
};
use crate::core::CraftoriaError;
use crate::memory::{
    CreateMemoryInput, MemoryRuntimePort, MemoryScope, MemoryScopeType, MemoryService,
    MemoryTrustLevel, RuntimeMemoryContextRequest, SecretHandlingPolicy,
};
use crate::security::CallerContext;

/// Bridges Category A's `contracts::memory::MemoryPort` to Category B's `MemoryService`
/// (`MemoryRuntimePort`), preserving strict domain isolation and `E3`/`I4`/`I6`/`I10` guards.
#[derive(Debug, Clone)]
pub struct MemoryPortAdapter {
    service: Arc<MemoryService>,
}

impl MemoryPortAdapter {
    pub fn new(service: Arc<MemoryService>) -> Self {
        Self { service }
    }

    pub fn service(&self) -> &Arc<MemoryService> {
        &self.service
    }
}

#[async_trait]
impl MemoryPort for MemoryPortAdapter {
    async fn retrieve_for_context(
        &self,
        query: MemoryContextQuery,
    ) -> Result<Vec<MemorySlice>, MemoryPortError> {
        let caller = if query.is_subagent {
            CallerContext::subagent(
                query.agent_id.clone(),
                "main",
                query.workspace_id.clone(),
                Some(query.session_id.clone()),
            )
        } else {
            CallerContext::main_agent(
                query.agent_id.clone(),
                query.workspace_id.clone(),
                Some(query.session_id.clone()),
            )
        };

        let request = RuntimeMemoryContextRequest {
            user_id: if query.allowed_scopes.contains(&ContractMemoryScopeType::User) {
                Some(query.user_id.clone())
            } else {
                None
            },
            agent_id: query.agent_id.clone(),
            workspace_id: if query
                .allowed_scopes
                .contains(&ContractMemoryScopeType::Project)
            {
                query.workspace_id.clone()
            } else {
                None
            },
            session_id: if query
                .allowed_scopes
                .contains(&ContractMemoryScopeType::Session)
            {
                Some(query.session_id.clone())
            } else {
                None
            },
            query: if query.query_text.trim().is_empty() {
                None
            } else {
                Some(query.query_text.clone())
            },
            max_results_per_scope: query.limit_per_scope.max(1),
            include_untrusted: false,
        };

        let bundle = self
            .service
            .retrieve_for_context_best_effort(&caller, request)
            .await
            .map_err(map_port_error)?;

        let mut slices = Vec::new();
        for (_tier, hit) in bundle.precedence_ordered() {
            let record = &hit.memory;
            let scope = match record.scope_type {
                MemoryScopeType::User => ContractMemoryScope::User {
                    user_id: record.scope_id.clone(),
                },
                MemoryScopeType::Project => ContractMemoryScope::Project {
                    workspace_id: record.scope_id.clone(),
                },
                MemoryScopeType::Agent => ContractMemoryScope::Agent {
                    agent_id: record.scope_id.clone(),
                },
                MemoryScopeType::Session => ContractMemoryScope::Session {
                    session_id: record.scope_id.clone(),
                },
            };

            if !query.allowed_scopes.contains(&scope.scope_type()) {
                continue;
            }

            slices.push(MemorySlice {
                id: record.id.clone(),
                scope,
                content: record.content.clone(),
                tags: record.tags.clone(),
                provenance_untrusted: record.trust_level == MemoryTrustLevel::UntrustedExternal,
                updated_at: record.updated_at.clone(),
            });
        }

        Ok(slices)
    }

    async fn record_session_note(&self, note: SessionMemoryNote) -> Result<(), MemoryPortError> {
        let caller = CallerContext::main_agent(
            "runtime",
            None,
            Some(note.session_id.clone()),
        );
        let input = CreateMemoryInput {
            scope: MemoryScope::session(note.session_id.clone()),
            content: note.content,
            tags: note.tags,
            source_session_id: Some(note.session_id),
            expires_at: note.expires_at,
            supersedes_memory_id: None,
            deduplicate: true,
            trust_level: MemoryTrustLevel::AgentExtracted,
            secret_policy: SecretHandlingPolicy::Redact,
        };

        self.service
            .store_memory(&caller, input)
            .await
            .map(|_| ())
            .map_err(map_port_error)
    }
}

fn map_port_error(err: CraftoriaError) -> MemoryPortError {
    match err {
        CraftoriaError::Forbidden { message, .. } => MemoryPortError::ScopeDenied(message),
        other => MemoryPortError::BackendUnavailable(other.client_message()),
    }
}
