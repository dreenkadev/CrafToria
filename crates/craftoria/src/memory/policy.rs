use crate::core::CraftoriaError;
use crate::security::{ActorIdentity, CallerContext};

use super::model::{MemoryRecord, MemoryScope, MemoryScopeType, MemoryTrustLevel};

/// Hard scope isolation & trust-boundary enforcement for Memory System (`B2`, `B3`, `B4`, `B6`, `E3`, `I6`, `I9`, `I10`).
#[derive(Debug, Default, Clone, Copy)]
pub struct MemoryPolicy;

impl MemoryPolicy {
    pub fn authorize_read_scope(
        caller: &CallerContext,
        scope: &MemoryScope,
    ) -> Result<(), CraftoriaError> {
        scope.validate()?;

        match &caller.actor {
            ActorIdentity::System => Ok(()),
            ActorIdentity::Owner { .. } => {
                if !caller.has_api_scope("memories:read") {
                    return Err(CraftoriaError::Forbidden {
                        code: "INSUFFICIENT_SCOPE",
                        message: "Missing required permission scope 'memories:read'.".to_owned(),
                    });
                }
                Ok(())
            }
            ActorIdentity::Agent {
                agent_id,
                granted_workspace_id,
                active_session_id,
                ..
            } => Self::authorize_agent_scope_access(
                agent_id,
                granted_workspace_id.as_deref(),
                active_session_id.as_deref(),
                scope,
            ),
        }
    }

    pub fn authorize_write_scope(
        caller: &CallerContext,
        scope: &MemoryScope,
        trust_level: MemoryTrustLevel,
        is_supersede_or_overwrite: bool,
    ) -> Result<(), CraftoriaError> {
        scope.validate()?;

        // Untrusted external inputs (`I10`: web, browser, MCP, webhooks) must never
        // be written into trusted persistent scopes (`User` or `Project`).
        if (caller.untrusted_origin || trust_level == MemoryTrustLevel::UntrustedExternal)
            && matches!(
                scope.scope_type,
                MemoryScopeType::User | MemoryScopeType::Project
            )
        {
            return Err(CraftoriaError::Forbidden {
                code: "UNTRUSTED_MEMORY_BLOCKED",
                message: "Untrusted external content cannot be saved directly into persistent user or project memory."
                    .to_owned(),
            });
        }

        match &caller.actor {
            ActorIdentity::System => Ok(()),
            ActorIdentity::Owner { .. } => {
                if !caller.has_api_scope("memories:write") {
                    return Err(CraftoriaError::Forbidden {
                        code: "INSUFFICIENT_SCOPE",
                        message: "Missing required permission scope 'memories:write'.".to_owned(),
                    });
                }
                Ok(())
            }
            ActorIdentity::Agent {
                agent_id,
                is_subagent,
                granted_workspace_id,
                active_session_id,
                can_write_user_memory,
                can_write_project_memory,
                can_modify_parent_or_project_memory,
                ..
            } => {
                Self::authorize_agent_scope_access(
                    agent_id,
                    granted_workspace_id.as_deref(),
                    active_session_id.as_deref(),
                    scope,
                )?;

                match scope.scope_type {
                    MemoryScopeType::User => {
                        if !can_write_user_memory {
                            return Err(CraftoriaError::Forbidden {
                                code: "MEMORY_WRITE_FORBIDDEN",
                                message: "Caller agent is not permitted to write user memory."
                                    .to_owned(),
                            });
                        }
                        if *is_subagent
                            && is_supersede_or_overwrite
                            && !can_modify_parent_or_project_memory
                        {
                            return Err(CraftoriaError::Forbidden {
                                code: "SUBAGENT_CURATION_FORBIDDEN",
                                message: "Subagents cannot overwrite or supersede user memories."
                                    .to_owned(),
                            });
                        }
                    }
                    MemoryScopeType::Project => {
                        if !can_write_project_memory {
                            return Err(CraftoriaError::Forbidden {
                                code: "MEMORY_WRITE_FORBIDDEN",
                                message: "Caller agent is not permitted to write project memory."
                                    .to_owned(),
                            });
                        }
                        if *is_subagent
                            && is_supersede_or_overwrite
                            && !can_modify_parent_or_project_memory
                        {
                            return Err(CraftoriaError::Forbidden {
                                code: "SUBAGENT_CURATION_FORBIDDEN",
                                message:
                                    "Subagents cannot overwrite or supersede project memories."
                                        .to_owned(),
                            });
                        }
                    }
                    MemoryScopeType::Agent | MemoryScopeType::Session => {}
                }

                Ok(())
            }
        }
    }

    pub fn authorize_modify_record(
        caller: &CallerContext,
        existing: &MemoryRecord,
    ) -> Result<(), CraftoriaError> {
        let scope = MemoryScope::new(existing.scope_type, existing.scope_id.clone());
        match &caller.actor {
            ActorIdentity::System => Ok(()),
            ActorIdentity::Owner { .. } => {
                if !caller.has_api_scope("memories:write") {
                    return Err(CraftoriaError::Forbidden {
                        code: "INSUFFICIENT_SCOPE",
                        message: "Missing required permission scope 'memories:write'.".to_owned(),
                    });
                }
                Ok(())
            }
            ActorIdentity::Agent {
                agent_id,
                is_subagent,
                granted_workspace_id,
                active_session_id,
                can_modify_parent_or_project_memory,
                ..
            } => {
                Self::authorize_agent_scope_access(
                    agent_id,
                    granted_workspace_id.as_deref(),
                    active_session_id.as_deref(),
                    &scope,
                )?;

                if *is_subagent
                    && matches!(
                        existing.scope_type,
                        MemoryScopeType::User | MemoryScopeType::Project
                    )
                    && !can_modify_parent_or_project_memory
                {
                    return Err(CraftoriaError::Forbidden {
                        code: "SUBAGENT_CURATION_FORBIDDEN",
                        message: "Subagents cannot update or delete user or project memories."
                            .to_owned(),
                    });
                }

                // Prevent a subagent from editing or deleting records authored by another agent
                // even inside shared workspace scope unless explicitly permitted.
                if *is_subagent
                    && let Some(author) = existing.created_by_agent_id.as_deref()
                    && author != agent_id
                    && !can_modify_parent_or_project_memory
                {
                    return Err(CraftoriaError::Forbidden {
                        code: "SUBAGENT_CURATION_FORBIDDEN",
                        message: "Subagent cannot mutate a memory created by a different agent."
                            .to_owned(),
                    });
                }

                Ok(())
            }
        }
    }

    pub fn authorize_delete_scope(
        caller: &CallerContext,
        scope: &MemoryScope,
    ) -> Result<(), CraftoriaError> {
        scope.validate()?;
        match &caller.actor {
            ActorIdentity::System => Ok(()),
            ActorIdentity::Owner { .. } => {
                if !caller.has_api_scope("memories:write") {
                    return Err(CraftoriaError::Forbidden {
                        code: "INSUFFICIENT_SCOPE",
                        message: "Missing required permission scope 'memories:write'.".to_owned(),
                    });
                }
                Ok(())
            }
            ActorIdentity::Agent { .. } => Err(CraftoriaError::Forbidden {
                code: "SCOPE_PURGE_FORBIDDEN",
                message: "Agents cannot bulk-delete an entire memory scope.".to_owned(),
            }),
        }
    }

    pub fn authorize_promotion(
        caller: &CallerContext,
        source: &MemoryRecord,
        target_scope: &MemoryScope,
    ) -> Result<(), CraftoriaError> {
        if source.scope_type != MemoryScopeType::Session {
            return Err(CraftoriaError::validation_field(
                "INVALID_PROMOTION_SOURCE",
                "session_memory_id",
                "only session-scoped memories can be promoted",
                "Source memory is not session-scoped.",
            ));
        }

        if !matches!(
            target_scope.scope_type,
            MemoryScopeType::User | MemoryScopeType::Project
        ) {
            return Err(CraftoriaError::validation_field(
                "INVALID_PROMOTION_TARGET",
                "target_scope",
                "promotion target must be user or project scope",
                "Session memories can only be promoted to user or project scope.",
            ));
        }

        // First verify caller may read the source session memory (`B4` isolation).
        Self::authorize_read_scope(
            caller,
            &MemoryScope::new(source.scope_type, source.scope_id.clone()),
        )?;

        // Untrusted external session notes (`I10`, `B4`) may only be promoted by explicit
        // owner curation after review, never autonomously by an agent.
        if source.trust_level == MemoryTrustLevel::UntrustedExternal {
            match &caller.actor {
                ActorIdentity::Owner { .. } if !caller.untrusted_origin => {}
                _ => {
                    return Err(CraftoriaError::Forbidden {
                        code: "UNTRUSTED_PROMOTION_BLOCKED",
                        message:
                            "Untrusted external session memory requires explicit owner curation before promotion."
                                .to_owned(),
                    });
                }
            }
        }

        Self::authorize_write_scope(caller, target_scope, MemoryTrustLevel::UserCurated, false)
    }

    fn authorize_agent_scope_access(
        caller_agent_id: &str,
        granted_workspace_id: Option<&str>,
        active_session_id: Option<&str>,
        requested_scope: &MemoryScope,
    ) -> Result<(), CraftoriaError> {
        match requested_scope.scope_type {
            MemoryScopeType::User => Ok(()),
            MemoryScopeType::Project => {
                if granted_workspace_id == Some(requested_scope.scope_id.as_str()) {
                    Ok(())
                } else {
                    Err(CraftoriaError::Forbidden {
                        code: "MEMORY_SCOPE_FORBIDDEN",
                        message: "Access denied: project memory belongs to a different workspace."
                            .to_owned(),
                    })
                }
            }
            MemoryScopeType::Agent => {
                if caller_agent_id == requested_scope.scope_id {
                    Ok(())
                } else {
                    Err(CraftoriaError::Forbidden {
                        code: "MEMORY_SCOPE_FORBIDDEN",
                        message: "Access denied: cannot access another agent's memory scope."
                            .to_owned(),
                    })
                }
            }
            MemoryScopeType::Session => {
                if active_session_id == Some(requested_scope.scope_id.as_str()) {
                    Ok(())
                } else {
                    Err(CraftoriaError::Forbidden {
                        code: "MEMORY_SCOPE_FORBIDDEN",
                        message: "Access denied: session memory belongs to a different session."
                            .to_owned(),
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_requires_explicit_read_and_write_scopes() {
        let read_only = CallerContext::owner("default", ["memories:read"]);
        let scope = MemoryScope::user("default");
        assert!(MemoryPolicy::authorize_read_scope(&read_only, &scope).is_ok());
        assert!(
            MemoryPolicy::authorize_write_scope(
                &read_only,
                &scope,
                MemoryTrustLevel::UserCurated,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn enforces_subagent_and_untrusted_origin_boundaries() {
        let sub =
            CallerContext::subagent("sub_1", "main_1", Some("ws_a".into()), Some("s1".into()));
        assert!(MemoryPolicy::authorize_read_scope(&sub, &MemoryScope::project("ws_a")).is_ok());
        assert!(MemoryPolicy::authorize_read_scope(&sub, &MemoryScope::project("ws_b")).is_err());
        assert!(MemoryPolicy::authorize_read_scope(&sub, &MemoryScope::agent("main_1")).is_err());
        assert!(
            MemoryPolicy::authorize_write_scope(
                &sub,
                &MemoryScope::project("ws_a"),
                MemoryTrustLevel::AgentExtracted,
                false
            )
            .is_err()
        );

        let untrusted = CallerContext::main_agent("main_1", Some("ws_a".into()), Some("s1".into()))
            .with_untrusted_origin(true);
        assert!(
            MemoryPolicy::authorize_write_scope(
                &untrusted,
                &MemoryScope::user("default"),
                MemoryTrustLevel::AgentExtracted,
                false
            )
            .is_err()
        );
    }
}
