use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{AgentStatus, TaskStatus};
use crate::storage::Database;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRoleRecord {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub system_prompt: String,
    pub default_model_id: Option<String>,
    pub default_profile_id: Option<String>,
    pub is_builtin: bool,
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

        Ok(Self { steps })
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
}

impl AgentRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn get_role(&self, role_id: &str) -> Result<Option<AgentRoleRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, description, system_prompt, default_model_id, default_profile_id, is_builtin
            FROM agent_roles WHERE id = ?
            "#,
        )
        .bind(role_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(|r| AgentRoleRecord {
            id: r.get("id"),
            name: r.get("name"),
            description: r.get("description"),
            system_prompt: r.get("system_prompt"),
            default_model_id: r.get("default_model_id"),
            default_profile_id: r.get("default_profile_id"),
            is_builtin: r.get::<i64, _>("is_builtin") == 1,
        }))
    }

    pub async fn create_agent(&self, input: CreateAgentInput) -> Result<AgentRecord> {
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

        self.get_agent(&id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("created agent missing immediately".into()))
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

    pub async fn list_agents(&self, enabled: Option<bool>) -> Result<Vec<AgentRecord>> {
        let enabled_int = enabled.map(|b| if b { 1i64 } else { 0i64 });
        let rows = sqlx::query(
            r#"
            SELECT id, name, role_id, workspace_id, permission_profile_id,
                   preferred_model_id, config_json, heartbeat_interval_sec, last_heartbeat_at,
                   status, enabled, created_at, updated_at
            FROM agents
            WHERE (? IS NULL OR enabled = ?)
            ORDER BY created_at ASC
            "#,
        )
        .bind(enabled_int)
        .bind(enabled_int)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_agent).collect())
    }

    pub async fn update_agent(
        &self,
        agent_id: &str,
        input: UpdateAgentInput,
    ) -> Result<AgentRecord> {
        let existing = self.get_agent(agent_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("AGENT_NOT_FOUND", format!("agent '{agent_id}' not found"))
        })?;

        let name = input.name.unwrap_or(existing.name);
        let workspace_id = input.workspace_id.unwrap_or(existing.workspace_id);
        let permission_profile_id = input
            .permission_profile_id
            .unwrap_or(existing.permission_profile_id);
        let preferred_model_id = input
            .preferred_model_id
            .unwrap_or(existing.preferred_model_id);
        let cfg = input.config_json.unwrap_or(existing.config_json);
        let cfg_str = serde_json::to_string(&cfg)
            .map_err(|e| CraftoriaError::validation("INVALID_CONFIG_JSON", e.to_string()))?;
        let enabled = input.enabled.unwrap_or(existing.enabled);
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            UPDATE agents
            SET name = ?, workspace_id = ?, permission_profile_id = ?,
                preferred_model_id = ?, config_json = ?, enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&name)
        .bind(&workspace_id)
        .bind(&permission_profile_id)
        .bind(&preferred_model_id)
        .bind(&cfg_str)
        .bind(if enabled { 1i64 } else { 0i64 })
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
        tx.commit().await?;

        self.get_agent(agent_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("AGENT_NOT_FOUND", "agent disappeared"))
    }

    pub async fn set_status(&self, agent_id: &str, status: AgentStatus) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE agents SET status = ?, updated_at = ? WHERE id = ?")
            .bind(status.as_str())
            .bind(&now)
            .bind(agent_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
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
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
        )
        .bind(agent_id)
        .fetch_one(self.db.read_pool())
        .await?;

        if active.0 > 0 {
            return Err(CraftoriaError::conflict(
                "AGENT_HAS_ACTIVE_TASKS",
                "cannot delete agent while active tasks exist",
            ));
        }

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM agents WHERE id = ?")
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
        Ok(())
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
}
