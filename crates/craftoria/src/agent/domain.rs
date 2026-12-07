use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{AgentStatus, DefaultRiskPolicy, SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::{PermissionEvaluator, intersect_profiles};
use crate::storage::{Database, insert_outbox_event};
use crate::tools::ToolRegistry;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRoleRecord {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub system_prompt: String,
    pub default_model_id: Option<String>,
    pub default_profile_id: Option<String>,
    pub is_builtin: bool,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateRoleInput {
    pub name: String,
    pub description: Option<String>,
    pub system_prompt: String,
    pub default_model_id: Option<String>,
    pub default_profile_id: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateRoleInput {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub system_prompt: Option<String>,
    pub default_model_id: Option<Option<String>>,
    pub default_profile_id: Option<Option<String>>,
    pub allowed_tools: Option<Option<Vec<String>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCapabilities {
    pub role_name: String,
    pub permission_profile_id: String,
    pub permission_profile_name: String,
    pub default_risk_policy: DefaultRiskPolicy,
    pub allowed_tools: Vec<String>,
    pub active_task_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDetails {
    #[serde(flatten)]
    pub agent: AgentRecord,
    pub role: AgentRoleRecord,
    pub capabilities: AgentCapabilities,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateAgentExtendedInput {
    pub name: Option<String>,
    pub role_id: Option<String>,
    pub workspace_id: Option<Option<String>>,
    pub permission_profile_id: Option<String>,
    pub preferred_model_id: Option<Option<String>>,
    pub config_json: Option<serde_json::Value>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRecord {
    pub id: String,
    pub name: String,
    pub role_id: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: String,
    pub preferred_model_id: Option<String>,
    pub config_json: serde_json::Value,
    pub heartbeat_interval_sec: Option<i64>,
    pub last_heartbeat_at: Option<String>,
    pub status: AgentStatus,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateAgentInput {
    pub name: String,
    pub role_id: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: String,
    pub preferred_model_id: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAgentInput {
    pub name: Option<String>,
    pub workspace_id: Option<Option<String>>,
    pub permission_profile_id: Option<String>,
    pub preferred_model_id: Option<Option<String>>,
    pub config_json: Option<serde_json::Value>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub step_id: String,
    pub description: String,
    pub status: PlanStepStatus,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Ordered multi-step reasoning plan (`A2`) with explicit dependency DAG validation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub steps: Vec<PlanStep>,
}

impl ExecutionPlan {
    pub fn new(steps: Vec<PlanStep>) -> Result<Self> {
        if steps.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_PLAN",
                "execution plan must contain at least one step",
            ));
        }

        let mut ids = HashSet::new();
        for s in &steps {
            if s.step_id.trim().is_empty() || s.description.trim().is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_PLAN_STEP",
                    "plan step_id and description must be non-empty",
                ));
            }
            if !ids.insert(s.step_id.clone()) {
                return Err(CraftoriaError::validation(
                    "DUPLICATE_PLAN_STEP",
                    format!("duplicate plan step_id '{}'", s.step_id),
                ));
            }
        }

        for s in &steps {
            for dep in &s.depends_on {
                if dep == &s.step_id || !ids.contains(dep) {
                    return Err(CraftoriaError::validation(
                        "INVALID_PLAN_DEPENDENCY",
                        format!(
                            "step '{}' references unknown or self dependency '{}'",
                            s.step_id, dep
                        ),
                    ));
                }
            }
        }

        // Cycle check via DFS.
        let adj: HashMap<&str, &[String]> = steps
            .iter()
            .map(|s| (s.step_id.as_str(), s.depends_on.as_slice()))
            .collect();
        let mut state: HashMap<&str, u8> = HashMap::new(); // 1=visiting, 2=visited
        for s in &steps {
            if has_cycle(s.step_id.as_str(), &adj, &mut state) {
                return Err(CraftoriaError::validation(
                    "PLAN_CYCLE_DETECTED",
                    "execution plan dependencies contain a cycle",
                ));
            }
        }

        let plan = Self { steps };
        // Enforce plan dependency ordering on every submitted plan (`F-25`):
        // a step cannot be marked Completed or InProgress if any prerequisite is not Completed.
        for s in &plan.steps {
            if matches!(
                s.status,
                PlanStepStatus::Completed | PlanStepStatus::InProgress
            ) && !plan.can_complete_step(&s.step_id)
            {
                return Err(CraftoriaError::validation(
                    "PLAN_DEPENDENCY_UNSATISFIED",
                    format!(
                        "step '{}' cannot be {:?} while prerequisite steps are not completed",
                        s.step_id, s.status
                    ),
                ));
            }
        }

        Ok(plan)
    }

    pub fn can_complete_step(&self, step_id: &str) -> bool {
        let Some(step) = self.steps.iter().find(|s| s.step_id == step_id) else {
            return false;
        };
        step.depends_on.iter().all(|dep_id| {
            self.steps
                .iter()
                .find(|d| &d.step_id == dep_id)
                .map(|d| d.status == PlanStepStatus::Completed)
                .unwrap_or(false)
        })
    }

    pub fn mark_step(
        &mut self,
        step_id: &str,
        new_status: PlanStepStatus,
        notes: Option<String>,
    ) -> Result<()> {
        if matches!(
            new_status,
            PlanStepStatus::InProgress | PlanStepStatus::Completed
        ) && !self.can_complete_step(step_id)
        {
            return Err(CraftoriaError::conflict(
                "PLAN_DEPENDENCY_UNSATISFIED",
                format!(
                    "cannot transition step '{step_id}' to {:?} while prerequisites are incomplete or failed",
                    new_status
                ),
            ));
        }

        let Some(step) = self.steps.iter_mut().find(|s| s.step_id == step_id) else {
            return Err(CraftoriaError::not_found(
                "PLAN_STEP_NOT_FOUND",
                format!("plan step '{step_id}' not found"),
            ));
        };

        step.status = new_status;
        if notes.is_some() {
            step.notes = notes;
        }
        Ok(())
    }

    pub fn has_failed_or_blocked_steps(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.status == PlanStepStatus::Failed)
    }

    pub fn all_satisfied(&self) -> bool {
        self.steps.iter().all(|s| {
            matches!(
                s.status,
                PlanStepStatus::Completed | PlanStepStatus::Skipped
            )
        })
    }
}

fn has_cycle<'a>(
    node: &'a str,
    adj: &HashMap<&'a str, &'a [String]>,
    state: &mut HashMap<&'a str, u8>,
) -> bool {
    match state.get(node).copied() {
        Some(1) => return true,
        Some(2) => return false,
        _ => {}
    }
    state.insert(node, 1);
    if let Some(deps) = adj.get(node) {
        for d in *deps {
            if has_cycle(d.as_str(), adj, state) {
                return true;
            }
        }
    }
    state.insert(node, 2);
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub id: String,
    pub session_id: Option<String>,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub goal_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub scheduled_job_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub hook_depth: u32,
    pub prompt_redacted: String,
    pub plan_json: Option<ExecutionPlan>,
    pub status: TaskStatus,
    pub iteration_count: u32,
    pub result_summary: Option<String>,
    pub error_json: Option<serde_json::Value>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEventRecord {
    pub id: String,
    pub task_id: String,
    pub seq_no: i64,
    pub event_type: String,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub payload_json: serde_json::Value,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub created_at: String,
}

#[derive(Clone)]
pub struct AgentRepository {
    db: Database,
    events: Option<EventBus>,
    audit: Option<AuditLogger>,
}

impl AgentRepository {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            events: None,
            audit: None,
        }
    }

    pub fn with_services(mut self, events: EventBus, audit: AuditLogger) -> Self {
        self.events = Some(events);
        self.audit = Some(audit);
        self
    }

    pub async fn get_role(&self, role_id: &str) -> Result<Option<AgentRoleRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, description, system_prompt, default_model_id,
                   default_profile_id, is_builtin, allowed_tools_json, created_at
            FROM agent_roles WHERE id = ?
            "#,
        )
        .bind(role_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_role))
    }

    pub async fn list_roles(&self) -> Result<Vec<AgentRoleRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, description, system_prompt, default_model_id,
                   default_profile_id, is_builtin, allowed_tools_json, created_at
            FROM agent_roles
            ORDER BY is_builtin DESC, name ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_role).collect())
    }

    pub async fn create_role(&self, input: CreateRoleInput) -> Result<AgentRoleRecord> {
        if input.name.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_ROLE_NAME",
                "role name cannot be empty",
            ));
        }
        if input.system_prompt.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_ROLE_PROMPT",
                "role system_prompt cannot be empty",
            ));
        }

        let id = format!("role_{}", new_id());
        let now = now_utc_iso();
        let allowed_tools_str = input
            .allowed_tools
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::validation("INVALID_ALLOWED_TOOLS", e.to_string()))?;

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO agent_roles (
                id, name, description, system_prompt, default_model_id,
                default_profile_id, is_builtin, allowed_tools_json, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, 0, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(input.name.trim())
        .bind(&input.description)
        .bind(&input.system_prompt)
        .bind(&input.default_model_id)
        .bind(&input.default_profile_id)
        .bind(&allowed_tools_str)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res {
            let msg = db_err.message();
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::conflict(
                    "ROLE_NAME_CONFLICT",
                    format!("role '{}' already exists", input.name),
                ));
            }
            if msg.contains("FOREIGN KEY") {
                return Err(CraftoriaError::validation(
                    "INVALID_REFERENCE",
                    "invalid default_model_id or default_profile_id",
                ));
            }
        }
        res?;
        tx.commit().await?;

        self.get_role(&id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("created role missing immediately".into()))
    }

    pub async fn update_role(
        &self,
        role_id: &str,
        input: UpdateRoleInput,
    ) -> Result<AgentRoleRecord> {
        let existing = self.get_role(role_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("ROLE_NOT_FOUND", format!("role '{role_id}' not found"))
        })?;

        let name = input
            .name
            .map(|n| n.trim().to_string())
            .unwrap_or(existing.name);
        if name.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_ROLE_NAME",
                "role name cannot be empty",
            ));
        }
        let description = input.description.unwrap_or(existing.description);
        let system_prompt = input.system_prompt.unwrap_or(existing.system_prompt);
        if system_prompt.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_ROLE_PROMPT",
                "role system_prompt cannot be empty",
            ));
        }
        let default_model_id = input.default_model_id.unwrap_or(existing.default_model_id);
        let default_profile_id = input
            .default_profile_id
            .unwrap_or(existing.default_profile_id);
        let allowed_tools = input.allowed_tools.unwrap_or(existing.allowed_tools);
        let allowed_tools_str = allowed_tools
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::validation("INVALID_ALLOWED_TOOLS", e.to_string()))?;

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            UPDATE agent_roles
            SET name = ?, description = ?, system_prompt = ?,
                default_model_id = ?, default_profile_id = ?, allowed_tools_json = ?
            WHERE id = ?
            "#,
        )
        .bind(&name)
        .bind(&description)
        .bind(&system_prompt)
        .bind(&default_model_id)
        .bind(&default_profile_id)
        .bind(&allowed_tools_str)
        .bind(role_id)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res {
            let msg = db_err.message();
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::conflict(
                    "ROLE_NAME_CONFLICT",
                    "role name already exists",
                ));
            }
            if msg.contains("FOREIGN KEY") {
                return Err(CraftoriaError::validation(
                    "INVALID_REFERENCE",
                    "invalid default_model_id or default_profile_id",
                ));
            }
        }
        res?;
        tx.commit().await?;

        self.get_role(role_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("ROLE_NOT_FOUND", "role disappeared"))
    }

    pub async fn delete_role(&self, role_id: &str) -> Result<()> {
        let existing = self.get_role(role_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("ROLE_NOT_FOUND", format!("role '{role_id}' not found"))
        })?;
        if existing.is_builtin {
            return Err(CraftoriaError::conflict(
                "CANNOT_DELETE_BUILTIN",
                "built-in roles cannot be deleted",
            ));
        }

        let active_agents: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM agents WHERE role_id = ?")
            .bind(role_id)
            .fetch_one(self.db.read_pool())
            .await?;
        let active_subagents: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM subagent_runs WHERE role_id = ?")
                .bind(role_id)
                .fetch_one(self.db.read_pool())
                .await?;
        if active_agents.0 > 0 || active_subagents.0 > 0 {
            return Err(CraftoriaError::conflict(
                "ROLE_IN_USE",
                "cannot delete role while agents or subagent runs reference it",
            ));
        }

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM agent_roles WHERE id = ?")
            .bind(role_id)
            .execute(&mut *tx)
            .await;
        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("FOREIGN KEY")
        {
            return Err(CraftoriaError::conflict(
                "ROLE_IN_USE",
                "cannot delete role referenced by agents or subagent history",
            ));
        }
        res?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn create_agent(&self, input: CreateAgentInput) -> Result<AgentRecord> {
        self.create_agent_with_correlation(input, None).await
    }

    pub async fn create_agent_with_correlation(
        &self,
        input: CreateAgentInput,
        correlation_id: Option<&str>,
    ) -> Result<AgentRecord> {
        if input.name.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_AGENT_NAME",
                "agent name cannot be empty",
            ));
        }

        let id = format!("ag_{}", new_id());
        let now = now_utc_iso();
        let cfg_val = if input.config_json.is_null() {
            serde_json::json!({})
        } else {
            input.config_json
        };
        let cfg_str = serde_json::to_string(&cfg_val)
            .map_err(|e| CraftoriaError::validation("INVALID_CONFIG_JSON", e.to_string()))?;

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO agents (
                id, name, role_id, workspace_id, permission_profile_id,
                preferred_model_id, config_json, status, enabled, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'idle', 1, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.name)
        .bind(&input.role_id)
        .bind(&input.workspace_id)
        .bind(&input.permission_profile_id)
        .bind(&input.preferred_model_id)
        .bind(&cfg_str)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res {
            let msg = db_err.message();
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::conflict(
                    "AGENT_NAME_CONFLICT",
                    format!("agent '{}' already exists", input.name),
                ));
            }
            if msg.contains("FOREIGN KEY") {
                return Err(CraftoriaError::validation(
                    "INVALID_REFERENCE",
                    "invalid role_id, workspace_id, permission_profile_id, or preferred_model_id",
                ));
            }
        }
        res?;
        tx.commit().await?;

        let created = self
            .get_agent(&id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("created agent missing immediately".into()))?;

        if let Some(bus) = &self.events {
            let corr = correlation_id
                .map(str::to_string)
                .unwrap_or_else(|| format!("cor_{}", new_id()));
            bus.publish(EventEnvelope::new(
                "agent.created",
                "agent-registry",
                SourceDomain::Agent,
                created.id.clone(),
                corr,
                None,
                serde_json::json!({
                    "agent_id": created.id,
                    "name": created.name,
                    "role_id": created.role_id,
                    "permission_profile_id": created.permission_profile_id,
                    "status": created.status.as_str(),
                    "enabled": created.enabled,
                }),
            ));
        }

        Ok(created)
    }

    pub async fn get_agent(&self, agent_id: &str) -> Result<Option<AgentRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, role_id, workspace_id, permission_profile_id,
                   preferred_model_id, config_json, heartbeat_interval_sec, last_heartbeat_at,
                   status, enabled, created_at, updated_at
            FROM agents WHERE id = ?
            "#,
        )
        .bind(agent_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_agent))
    }

    pub async fn get_agent_details(
        &self,
        agent_id: &str,
        permissions: &PermissionEvaluator,
        tools_registry: &ToolRegistry,
    ) -> Result<Option<AgentDetails>> {
        let Some(agent) = self.get_agent(agent_id).await? else {
            return Ok(None);
        };
        let role = self.get_role(&agent.role_id).await?.ok_or_else(|| {
            CraftoriaError::Internal(format!("role '{}' missing for agent", agent.role_id))
        })?;
        let profile = permissions
            .load_profile(&agent.permission_profile_id)
            .await?;
        let effective = profile
            .as_ref()
            .and_then(|p| intersect_profiles(&[p], role.allowed_tools.as_deref()));
        let allowed_tools = tools_registry
            .discover_for_profile(effective.as_ref(), None)
            .await?
            .into_iter()
            .map(|t| t.name)
            .collect();

        let active_tasks: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT', 'PAUSED')",
        )
        .bind(&agent.id)
        .fetch_one(self.db.read_pool())
        .await?;

        let capabilities = AgentCapabilities {
            role_name: role.name.clone(),
            permission_profile_id: agent.permission_profile_id.clone(),
            permission_profile_name: profile
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "missing".to_string()),
            default_risk_policy: profile
                .as_ref()
                .map(|p| p.default_risk_policy)
                .unwrap_or(DefaultRiskPolicy::DenyAll),
            allowed_tools,
            active_task_count: active_tasks.0,
        };

        Ok(Some(AgentDetails {
            agent,
            role,
            capabilities,
        }))
    }

    pub async fn list_agents(&self, enabled: Option<bool>) -> Result<Vec<AgentRecord>> {
        let (items, _) = self
            .list_agents_page(enabled, None, false, None, 100)
            .await?;
        Ok(items)
    }

    pub async fn list_agents_page(
        &self,
        enabled: Option<bool>,
        status: Option<AgentStatus>,
        include_subagents: bool,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<AgentRecord>, Option<String>)> {
        let enabled_int = enabled.map(|b| if b { 1i64 } else { 0i64 });
        let status_str = status.map(|s| s.as_str().to_string());
        let capped = limit.clamp(1, 100) as i64;
        let sub_flag = if include_subagents { 1i64 } else { 0i64 };

        let decoded_cursor = match cursor.map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => {
                let (ts, id) = c.split_once('|').ok_or_else(|| {
                    CraftoriaError::bad_request("INVALID_CURSOR", "malformed agent cursor")
                })?;
                if ts.is_empty() || id.is_empty() {
                    return Err(CraftoriaError::bad_request(
                        "INVALID_CURSOR",
                        "malformed agent cursor",
                    ));
                }
                Some((ts.to_string(), id.to_string()))
            }
            None => None,
        };

        let rows = sqlx::query(
            r#"
            SELECT id, name, role_id, workspace_id, permission_profile_id,
                   preferred_model_id, config_json, heartbeat_interval_sec, last_heartbeat_at,
                   status, enabled, created_at, updated_at
            FROM agents
            WHERE (? IS NULL OR enabled = ?)
              AND (? IS NULL OR status = ?)
              AND (? = 1 OR COALESCE(json_extract(config_json, '$.is_subagent'), 0) = 0)
              AND (
                    ? IS NULL
                 OR created_at > ?
                 OR (created_at = ? AND id > ?)
              )
            ORDER BY created_at ASC, id ASC
            LIMIT ?
            "#,
        )
        .bind(enabled_int)
        .bind(enabled_int)
        .bind(&status_str)
        .bind(&status_str)
        .bind(sub_flag)
        .bind(decoded_cursor.as_ref().map(|c| c.0.as_str()))
        .bind(decoded_cursor.as_ref().map(|c| c.0.as_str()))
        .bind(decoded_cursor.as_ref().map(|c| c.0.as_str()))
        .bind(decoded_cursor.as_ref().map(|c| c.1.as_str()))
        .bind(capped + 1)
        .fetch_all(self.db.read_pool())
        .await?;

        let mut items: Vec<AgentRecord> = rows.into_iter().map(row_to_agent).collect();
        let next_cursor = if items.len() as i64 > capped {
            items.pop();
            items.last().map(|a| format!("{}|{}", a.created_at, a.id))
        } else {
            None
        };

        Ok((items, next_cursor))
    }

    pub async fn update_agent(
        &self,
        agent_id: &str,
        input: UpdateAgentInput,
    ) -> Result<AgentRecord> {
        self.update_agent_extended(
            agent_id,
            UpdateAgentExtendedInput {
                name: input.name,
                role_id: None,
                workspace_id: input.workspace_id,
                permission_profile_id: input.permission_profile_id,
                preferred_model_id: input.preferred_model_id,
                config_json: input.config_json,
                enabled: input.enabled,
            },
            "system",
            None,
        )
        .await
    }

    pub async fn update_agent_extended(
        &self,
        agent_id: &str,
        input: UpdateAgentExtendedInput,
        actor_id: &str,
        correlation_id: Option<&str>,
    ) -> Result<AgentRecord> {
        let existing = self.get_agent(agent_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("AGENT_NOT_FOUND", format!("agent '{agent_id}' not found"))
        })?;

        let name = input.name.unwrap_or(existing.name.clone());
        if name.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_AGENT_NAME",
                "agent name cannot be empty",
            ));
        }
        let role_id = input.role_id.unwrap_or(existing.role_id.clone());
        let workspace_id = input.workspace_id.unwrap_or(existing.workspace_id.clone());
        let permission_profile_id = input
            .permission_profile_id
            .unwrap_or(existing.permission_profile_id.clone());
        let preferred_model_id = input
            .preferred_model_id
            .unwrap_or(existing.preferred_model_id.clone());
        let cfg = input.config_json.unwrap_or(existing.config_json.clone());
        let cfg_str = serde_json::to_string(&cfg)
            .map_err(|e| CraftoriaError::validation("INVALID_CONFIG_JSON", e.to_string()))?;
        let enabled = input.enabled.unwrap_or(existing.enabled);
        let now = now_utc_iso();
        let corr = correlation_id
            .map(str::to_string)
            .unwrap_or_else(|| format!("cor_{}", new_id()));

        let profile_changed = permission_profile_id != existing.permission_profile_id;

        // Check if active tasks are running before flipping status when disabling (`E5` L2209).
        let active_tasks: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
        )
        .bind(agent_id)
        .fetch_one(self.db.read_pool())
        .await?;

        let next_status = if !enabled && active_tasks.0 == 0 {
            AgentStatus::Disabled
        } else if enabled && existing.status == AgentStatus::Disabled {
            AgentStatus::Idle
        } else {
            existing.status
        };
        let status_changed = next_status != existing.status;

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            UPDATE agents
            SET name = ?, role_id = ?, workspace_id = ?, permission_profile_id = ?,
                preferred_model_id = ?, config_json = ?, enabled = ?, status = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&name)
        .bind(&role_id)
        .bind(&workspace_id)
        .bind(&permission_profile_id)
        .bind(&preferred_model_id)
        .bind(&cfg_str)
        .bind(if enabled { 1i64 } else { 0i64 })
        .bind(next_status.as_str())
        .bind(&now)
        .bind(agent_id)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res {
            let msg = db_err.message();
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::conflict(
                    "AGENT_NAME_CONFLICT",
                    "agent name already exists",
                ));
            }
            if msg.contains("FOREIGN KEY") {
                return Err(CraftoriaError::validation(
                    "INVALID_REFERENCE",
                    "invalid FK reference",
                ));
            }
        }
        res?;

        if profile_changed && let Some(audit) = &self.audit {
            audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: "agent.permission_profile_changed".to_string(),
                        target_resource: format!("agent:{agent_id}"),
                        outcome: "allow".to_string(),
                        metadata: serde_json::json!({
                            "from_profile_id": existing.permission_profile_id,
                            "to_profile_id": permission_profile_id,
                        }),
                        correlation_id: Some(corr.clone()),
                    },
                )
                .await?;
        }

        let mut status_evt: Option<EventEnvelope> = None;
        if status_changed {
            let evt = EventEnvelope::new(
                "agent.status_changed",
                "agent-registry",
                SourceDomain::Agent,
                agent_id.to_string(),
                corr.clone(),
                None,
                serde_json::json!({
                    "agent_id": agent_id,
                    "from_status": existing.status.as_str(),
                    "status": next_status.as_str(),
                    "enabled": enabled,
                }),
            );
            insert_outbox_event(&mut tx, &evt).await?;
            status_evt = Some(evt);
        }

        tx.commit().await?;

        let updated = self
            .get_agent(agent_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("AGENT_NOT_FOUND", "agent disappeared"))?;

        if let Some(bus) = &self.events {
            if let Some(evt) = status_evt {
                bus.publish(evt);
            }
            bus.publish(EventEnvelope::new(
                "agent.updated",
                "agent-registry",
                SourceDomain::Agent,
                updated.id.clone(),
                corr,
                None,
                serde_json::json!({
                    "agent_id": updated.id,
                    "name": updated.name,
                    "role_id": updated.role_id,
                    "permission_profile_id": updated.permission_profile_id,
                    "enabled": updated.enabled,
                    "status": updated.status.as_str(),
                }),
            ));
        }

        Ok(updated)
    }

    pub async fn set_status(&self, agent_id: &str, status: AgentStatus) -> Result<()> {
        self.set_status_with_correlation(agent_id, status, None)
            .await
    }

    pub async fn set_status_with_correlation(
        &self,
        agent_id: &str,
        status: AgentStatus,
        correlation_id: Option<&str>,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let current_row: Option<(String, i64)> =
            sqlx::query_as("SELECT status, enabled FROM agents WHERE id = ?")
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some((prev_status_str, enabled_int)) = current_row else {
            return Ok(());
        };

        // If agent was disabled while finishing an active task, finalize into `disabled` when going idle.
        let effective_status = if status == AgentStatus::Idle && enabled_int == 0 {
            AgentStatus::Disabled
        } else {
            status
        };

        if prev_status_str == effective_status.as_str() {
            return Ok(());
        }

        sqlx::query("UPDATE agents SET status = ?, updated_at = ? WHERE id = ?")
            .bind(effective_status.as_str())
            .bind(&now)
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;

        let corr = correlation_id
            .map(str::to_string)
            .unwrap_or_else(|| format!("cor_{}", new_id()));
        let evt = EventEnvelope::new(
            "agent.status_changed",
            "agent-runtime",
            SourceDomain::Agent,
            agent_id.to_string(),
            corr,
            None,
            serde_json::json!({
                "agent_id": agent_id,
                "from_status": prev_status_str,
                "status": effective_status.as_str(),
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        if let Some(bus) = &self.events {
            bus.publish(evt);
        }
        Ok(())
    }

    pub async fn set_heartbeat_interval(
        &self,
        agent_id: &str,
        heartbeat_interval_sec: Option<i64>,
    ) -> Result<AgentRecord> {
        if let Some(sec) = heartbeat_interval_sec
            && sec <= 0
        {
            return Err(CraftoriaError::validation_field(
                "INVALID_HEARTBEAT_INTERVAL",
                "heartbeat_interval_sec",
                "heartbeat_interval_sec must be > 0",
                "invalid heartbeat interval",
            ));
        }
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "UPDATE agents SET heartbeat_interval_sec = ?, updated_at = ? WHERE id = ?",
        )
        .bind(heartbeat_interval_sec)
        .bind(&now)
        .bind(agent_id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "AGENT_NOT_FOUND",
                format!("agent '{agent_id}' not found"),
            ));
        }
        tx.commit().await?;
        self.get_agent(agent_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("AGENT_NOT_FOUND", "agent disappeared"))
    }

    pub async fn touch_heartbeat(&self, agent_id: &str, timestamp_iso: &str) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE agents SET last_heartbeat_at = ?, updated_at = ? WHERE id = ?")
            .bind(timestamp_iso)
            .bind(timestamp_iso)
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn list_heartbeat_enabled_agents(&self) -> Result<Vec<AgentRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, role_id, workspace_id, permission_profile_id,
                   preferred_model_id, config_json, heartbeat_interval_sec, last_heartbeat_at,
                   status, enabled, created_at, updated_at
            FROM agents
            WHERE enabled = 1 AND status != 'disabled' AND heartbeat_interval_sec IS NOT NULL
            ORDER BY created_at ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;
        Ok(rows.into_iter().map(row_to_agent).collect())
    }

    pub async fn delete_agent(&self, agent_id: &str) -> Result<()> {
        let active: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT', 'PAUSED')",
        )
        .bind(agent_id)
        .fetch_one(self.db.read_pool())
        .await?;

        let active_sub: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM subagent_runs WHERE (parent_agent_id = ? OR child_agent_id = ?) AND status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL')",
        )
        .bind(agent_id)
        .bind(agent_id)
        .fetch_one(self.db.read_pool())
        .await?;

        if active.0 > 0 || active_sub.0 > 0 {
            return Err(CraftoriaError::conflict(
                "AGENT_HAS_ACTIVE_TASKS",
                "cannot delete agent while active tasks or subagent runs exist",
            ));
        }

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(agent_id)
            .execute(&mut *tx)
            .await;
        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("FOREIGN KEY")
        {
            return Err(CraftoriaError::conflict(
                "AGENT_REFERENCED_BY_HISTORY",
                "cannot delete agent referenced by existing sessions, tasks, or subagent history; disable it instead",
            ));
        }
        let res = res?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::not_found(
                "AGENT_NOT_FOUND",
                format!("agent '{agent_id}' not found"),
            ));
        }
        tx.commit().await?;
        Ok(())
    }
}

fn row_to_role(r: sqlx::sqlite::SqliteRow) -> AgentRoleRecord {
    let tools_str: Option<String> = r.get("allowed_tools_json");
    let allowed_tools = tools_str.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok());
    AgentRoleRecord {
        id: r.get("id"),
        name: r.get("name"),
        description: r.get("description"),
        system_prompt: r.get("system_prompt"),
        default_model_id: r.get("default_model_id"),
        default_profile_id: r.get("default_profile_id"),
        is_builtin: r.get::<i64, _>("is_builtin") == 1,
        allowed_tools,
        created_at: r.get("created_at"),
    }
}

fn row_to_agent(r: sqlx::sqlite::SqliteRow) -> AgentRecord {
    let cfg_str: String = r.get("config_json");
    let status_str: String = r.get("status");
    AgentRecord {
        id: r.get("id"),
        name: r.get("name"),
        role_id: r.get("role_id"),
        workspace_id: r.get("workspace_id"),
        permission_profile_id: r.get("permission_profile_id"),
        preferred_model_id: r.get("preferred_model_id"),
        config_json: serde_json::from_str(&cfg_str).unwrap_or(serde_json::json!({})),
        heartbeat_interval_sec: r.get("heartbeat_interval_sec"),
        last_heartbeat_at: r.get("last_heartbeat_at"),
        status: AgentStatus::from_db(&status_str).unwrap_or(AgentStatus::Idle),
        enabled: r.get::<i64, _>("enabled") == 1,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_plan_rejects_cycles_and_enforces_dependencies() {
        let cyclic = ExecutionPlan::new(vec![
            PlanStep {
                step_id: "s1".into(),
                description: "A".into(),
                status: PlanStepStatus::Pending,
                depends_on: vec!["s2".into()],
                notes: None,
            },
            PlanStep {
                step_id: "s2".into(),
                description: "B".into(),
                status: PlanStepStatus::Pending,
                depends_on: vec!["s1".into()],
                notes: None,
            },
        ]);
        assert!(cyclic.is_err());

        let mut valid = ExecutionPlan::new(vec![
            PlanStep {
                step_id: "s1".into(),
                description: "First".into(),
                status: PlanStepStatus::Pending,
                depends_on: vec![],
                notes: None,
            },
            PlanStep {
                step_id: "s2".into(),
                description: "Second".into(),
                status: PlanStepStatus::Pending,
                depends_on: vec!["s1".into()],
                notes: None,
            },
        ])
        .unwrap();

        assert!(
            valid
                .mark_step("s2", PlanStepStatus::Completed, None)
                .is_err()
        );
        valid
            .mark_step("s1", PlanStepStatus::Completed, None)
            .unwrap();
        valid
            .mark_step("s2", PlanStepStatus::Completed, None)
            .unwrap();
        assert!(valid.all_satisfied());
    }

    #[tokio::test]
    async fn unit_agent_and_role_repository_lifecycle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::connect(&crate::core::config::DatabaseConfig {
            path: tmp.path().join("agent_repo_unit.db"),
            read_pool_max_connections: 4,
            busy_timeout_ms: 5000,
            write_queue_capacity: 64,
        })
        .await
        .unwrap();

        let repo = AgentRepository::new(db.clone());

        // Built-in roles and default Main Agent seeded.
        let roles = repo.list_roles().await.unwrap();
        for expected in [
            "role_main",
            "role_researcher",
            "role_coder",
            "role_tester",
            "role_reviewer",
        ] {
            assert!(roles.iter().any(|r| r.id == expected), "missing {expected}");
        }
        assert!(repo.get_agent("ag_main").await.unwrap().is_some());

        // Cannot delete built-in role.
        assert!(repo.delete_role("role_main").await.is_err());

        // Custom role CRUD & in-use protection.
        let custom_role = repo
            .create_role(CreateRoleInput {
                name: "Auditor".into(),
                description: Some("Security auditor".into()),
                system_prompt: "Audit carefully".into(),
                default_model_id: None,
                default_profile_id: Some("prof_restricted".into()),
                allowed_tools: Some(vec!["read_file".into()]),
            })
            .await
            .unwrap();

        let updated_role = repo
            .update_role(
                &custom_role.id,
                UpdateRoleInput {
                    description: Some(Some("Updated auditor".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated_role.description.as_deref(), Some("Updated auditor"));

        let agent = repo
            .create_agent(CreateAgentInput {
                name: "Auditor Bot".into(),
                role_id: custom_role.id.clone(),
                workspace_id: None,
                permission_profile_id: "prof_restricted".into(),
                preferred_model_id: None,
                config_json: serde_json::json!({}),
            })
            .await
            .unwrap();

        // Deleting role referenced by agent fails with conflict.
        assert!(repo.delete_role(&custom_role.id).await.is_err());

        // Disabling idle agent flips status to Disabled, re-enabling returns to Idle.
        let disabled = repo
            .update_agent_extended(
                &agent.id,
                UpdateAgentExtendedInput {
                    enabled: Some(false),
                    ..Default::default()
                },
                "owner",
                None,
            )
            .await
            .unwrap();
        assert!(!disabled.enabled);
        assert_eq!(disabled.status, AgentStatus::Disabled);

        let reenabled = repo
            .update_agent_extended(
                &agent.id,
                UpdateAgentExtendedInput {
                    enabled: Some(true),
                    ..Default::default()
                },
                "owner",
                None,
            )
            .await
            .unwrap();
        assert!(reenabled.enabled);
        assert_eq!(reenabled.status, AgentStatus::Idle);

        repo.delete_agent(&agent.id).await.unwrap();
        repo.delete_role(&custom_role.id).await.unwrap();
        db.shutdown().await;
    }
}
