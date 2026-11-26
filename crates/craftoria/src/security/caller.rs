use std::collections::BTreeSet;

use crate::core::new_uuid;

/// Authenticated caller identity enforced by backend policy (`I8`, `I9`, `E1`, `E3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActorIdentity {
    /// Human owner authenticated via API gateway / Dashboard (`I8`/`I9`).
    Owner {
        user_id: String,
        device_id: Option<String>,
        api_scopes: BTreeSet<String>,
    },
    /// Runtime agent or delegated subagent executing inside isolated bounds (`E1`/`E3`).
    Agent {
        agent_id: String,
        is_subagent: bool,
        parent_agent_id: Option<String>,
        granted_workspace_id: Option<String>,
        active_session_id: Option<String>,
        can_write_user_memory: bool,
        can_write_project_memory: bool,
        can_modify_parent_or_project_memory: bool,
    },
    /// Internal trusted system maintenance caller (e.g. cleanup, retention reaper).
    System,
}

/// Security context propagated across service boundaries for authorization,
/// isolation (`B6`, `E3`, `I6`), prompt-injection guarding (`I10`), and tracing (`K1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerContext {
    pub actor: ActorIdentity,
    pub correlation_id: String,
    pub request_id: Option<String>,
    /// True when the operation is derived from untrusted external input (`D5`/`D6`/`D7`/`F5`).
    pub untrusted_origin: bool,
}

impl CallerContext {
    pub fn owner(
        user_id: impl Into<String>,
        scopes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            actor: ActorIdentity::Owner {
                user_id: user_id.into(),
                device_id: None,
                api_scopes: scopes.into_iter().map(Into::into).collect(),
            },
            correlation_id: new_uuid(),
            request_id: None,
            untrusted_origin: false,
        }
    }

    pub fn main_agent(
        agent_id: impl Into<String>,
        granted_workspace_id: Option<String>,
        active_session_id: Option<String>,
    ) -> Self {
        Self {
            actor: ActorIdentity::Agent {
                agent_id: agent_id.into(),
                is_subagent: false,
                parent_agent_id: None,
                granted_workspace_id,
                active_session_id,
                can_write_user_memory: true,
                can_write_project_memory: true,
                can_modify_parent_or_project_memory: true,
            },
            correlation_id: new_uuid(),
            request_id: None,
            untrusted_origin: false,
        }
    }

    pub fn subagent(
        agent_id: impl Into<String>,
        parent_agent_id: impl Into<String>,
        granted_workspace_id: Option<String>,
        active_session_id: Option<String>,
    ) -> Self {
        Self {
            actor: ActorIdentity::Agent {
                agent_id: agent_id.into(),
                is_subagent: true,
                parent_agent_id: Some(parent_agent_id.into()),
                granted_workspace_id,
                active_session_id,
                can_write_user_memory: false,
                can_write_project_memory: false,
                can_modify_parent_or_project_memory: false,
            },
            correlation_id: new_uuid(),
            request_id: None,
            untrusted_origin: false,
        }
    }

    pub fn system() -> Self {
        Self {
            actor: ActorIdentity::System,
            correlation_id: new_uuid(),
            request_id: None,
            untrusted_origin: false,
        }
    }

    pub fn with_correlation_id(mut self, correlation_id: impl Into<String>) -> Self {
        self.correlation_id = correlation_id.into();
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    pub fn with_untrusted_origin(mut self, untrusted: bool) -> Self {
        self.untrusted_origin = untrusted;
        self
    }

    pub fn has_api_scope(&self, required: &str) -> bool {
        match &self.actor {
            ActorIdentity::Owner { api_scopes, .. } => {
                api_scopes.contains("*") || api_scopes.contains(required)
            }
            ActorIdentity::System => true,
            ActorIdentity::Agent { .. } => false,
        }
    }
}
