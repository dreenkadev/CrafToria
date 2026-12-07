use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::agent::domain::TaskRecord;
use crate::agent::runtime::task_repo::CreateTaskRowInput;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode, SubmitTaskInput, TaskOrigin};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Completed,
    Cancelled,
}

impl GoalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalProgressSummary {
    pub total_tasks: usize,
    pub completed_tasks: usize,
    pub failed_tasks: usize,
    pub cancelled_tasks: usize,
    pub blocked_or_waiting_tasks: usize,
    pub running_tasks: usize,
    pub pending_tasks: usize,
    pub progress_percent: f64,
    pub has_failures: bool,
    pub is_blocked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalTaskSummary {
    pub id: String,
    pub agent_id: String,
    pub prompt_redacted: String,
    pub status: String,
    pub result_summary: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalRecord {
    pub id: String,
    pub workspace_id: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub priority: i64,
    pub status: GoalStatus,
    pub progress: GoalProgressSummary,
    pub tasks: Vec<GoalTaskSummary>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DecomposeTaskSpec {
    pub agent_id: String,
    pub prompt: String,
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub auto_dispatch: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateGoalInput {
    pub title: String,
    pub description: Option<String>,
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub tasks: Vec<DecomposeTaskSpec>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateGoalInput {
    pub title: Option<String>,
    pub description: Option<Option<String>>,
    pub workspace_id: Option<Option<String>>,
    pub priority: Option<i64>,
    pub status: Option<GoalStatus>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ListGoalsFilter {
    pub workspace_id: Option<String>,
    pub status: Option<GoalStatus>,
}

/// Manages persistent user objectives (`M2`) decomposed into backend `tasks` rows.
/// Strictly separate from World Quest / RPG systems (`W21`, `W29`).
#[derive(Clone)]
pub struct GoalService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    runtime: AgentRuntimeEngine,
}

impl GoalService {
    pub fn new(
        db: Database,
        events: EventBus,
        audit: AuditLogger,
        runtime: AgentRuntimeEngine,
    ) -> Self {
        Self {
            db,
            events,
            audit,
            runtime,
        }
    }

    pub async fn create_goal(
        &self,
        input: CreateGoalInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<GoalRecord> {
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(CraftoriaError::validation_field(
                "EMPTY_GOAL_TITLE",
                "title",
                "goal title cannot be empty",
                "Goal title cannot be empty.",
            ));
        }

        if let Some(ref ws_id) = input.workspace_id {
            self.verify_workspace_exists(ws_id).await?;
        }
        for spec in &input.tasks {
            if spec.prompt.trim().is_empty() {
                return Err(CraftoriaError::validation(
                    "EMPTY_SUBTASK_PROMPT",
                    "decomposed goal task prompt cannot be empty",
                ));
            }
            self.verify_agent_exists(&spec.agent_id).await?;
            if let Some(ref ws_id) = spec.workspace_id {
                self.verify_workspace_exists(ws_id).await?;
            }
        }

        let goal_id = format!("gol_{}", new_id());
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO goals (id, workspace_id, title, description, priority, status, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, 'active', ?, ?)
            "#,
        )
        .bind(&goal_id)
        .bind(&input.workspace_id)
        .bind(&title)
        .bind(&input.description)
        .bind(input.priority)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let evt = EventEnvelope::new(
            "goal.created",
            "goal-svc",
            SourceDomain::Agent,
            goal_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "goal_id": goal_id,
                "title": title,
                "workspace_id": input.workspace_id,
                "priority": input.priority,
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "goal.created".to_string(),
                    target_resource: format!("goal:{goal_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "goal_id": goal_id,
                        "priority": input.priority,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;
        self.events.publish(evt);

        if !input.tasks.is_empty() {
            let _ = self
                .decompose_goal(&goal_id, input.tasks, actor_id, correlation_id)
                .await?;
        }

        self.get_goal(&goal_id).await
    }

    pub async fn get_goal(&self, goal_id: &str) -> Result<GoalRecord> {
        let row = sqlx::query(
            "SELECT id, workspace_id, title, description, priority, status, created_at, updated_at FROM goals WHERE id = ?",
        )
        .bind(goal_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found("GOAL_NOT_FOUND", format!("goal '{goal_id}' not found"))
        })?;

        self.hydrate_goal_row(row).await
    }

    pub async fn list_goals(&self, filter: &ListGoalsFilter) -> Result<Vec<GoalRecord>> {
        let mut qb = sqlx::QueryBuilder::new(
            "SELECT id, workspace_id, title, description, priority, status, created_at, updated_at FROM goals WHERE 1=1",
        );
        if let Some(ref ws_id) = filter.workspace_id {
            qb.push(" AND workspace_id = ");
            qb.push_bind(ws_id);
        }
        if let Some(status) = filter.status {
            qb.push(" AND status = ");
            qb.push_bind(status.as_str());
        }
        qb.push(" ORDER BY priority DESC, created_at DESC LIMIT 200");

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        // Batch-fetch all tasks for returned goals in ONE query instead of N+1 (`F-31`).
        let goal_ids: Vec<String> = rows.iter().map(|r| r.get("id")).collect();
        let mut tqb = sqlx::QueryBuilder::new(
            "SELECT id, goal_id, agent_id, prompt_redacted, status, result_summary, updated_at FROM tasks WHERE goal_id IN (",
        );
        {
            let mut sep = tqb.separated(", ");
            for gid in &goal_ids {
                sep.push_bind(gid);
            }
        }
        tqb.push(") ORDER BY created_at ASC");
        let all_task_rows = tqb.build().fetch_all(self.db.read_pool()).await?;

        let mut tasks_by_goal: std::collections::HashMap<String, Vec<sqlx::sqlite::SqliteRow>> =
            std::collections::HashMap::new();
        for tr in all_task_rows {
            if let Some(gid) = tr.get::<Option<String>, _>("goal_id") {
                tasks_by_goal.entry(gid).or_default().push(tr);
            }
        }

        let mut goals = Vec::with_capacity(rows.len());
        for row in rows {
            let gid: String = row.get("id");
            let task_rows = tasks_by_goal.remove(&gid).unwrap_or_default();
            goals.push(build_goal_record(row, task_rows));
        }
        Ok(goals)
    }

    pub async fn update_goal(
        &self,
        goal_id: &str,
        input: UpdateGoalInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<GoalRecord> {
        let existing = self.get_goal(goal_id).await?;
        let next_title = match input.title {
            Some(t) => {
                let trimmed = t.trim().to_string();
                if trimmed.is_empty() {
                    return Err(CraftoriaError::validation(
                        "EMPTY_GOAL_TITLE",
                        "goal title cannot be empty",
                    ));
                }
                trimmed
            }
            None => existing.title.clone(),
        };
        let next_desc = match input.description {
            Some(d) => d,
            None => existing.description.clone(),
        };
        let next_ws = match input.workspace_id {
            Some(w) => {
                if let Some(ref id) = w {
                    self.verify_workspace_exists(id).await?;
                }
                w
            }
            None => existing.workspace_id.clone(),
        };
        let next_priority = input.priority.unwrap_or(existing.priority);
        let next_status = input.status.unwrap_or(existing.status);

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        // Re-check linked task completion atomically inside the write lock (`AC-M2-001`, `F-21`).
        if next_status == GoalStatus::Completed {
            let task_statuses: Vec<(String,)> =
                sqlx::query_as("SELECT status FROM tasks WHERE goal_id = ?")
                    .bind(goal_id)
                    .fetch_all(&mut *tx)
                    .await?;
            let total = task_statuses.len();
            if total > 0 {
                let completed = task_statuses
                    .iter()
                    .filter(|(s,)| TaskStatus::from_db(s) == Some(TaskStatus::Completed))
                    .count();
                let failed = task_statuses
                    .iter()
                    .filter(|(s,)| TaskStatus::from_db(s) == Some(TaskStatus::Failed))
                    .count();
                let blocked = task_statuses
                    .iter()
                    .filter(|(s,)| {
                        matches!(
                            TaskStatus::from_db(s),
                            Some(
                                TaskStatus::AwaitingApproval
                                    | TaskStatus::WaitingForInput
                                    | TaskStatus::Paused
                            )
                        )
                    })
                    .count();
                if failed > 0 || completed < total {
                    return Err(CraftoriaError::conflict(
                        "GOAL_INCOMPLETE_TASKS",
                        format!(
                            "cannot complete goal '{goal_id}': {completed}/{total} tasks completed ({failed} failed, {blocked} blocked)"
                        ),
                    ));
                }
            }
        }
        sqlx::query(
            r#"
            UPDATE goals
            SET title = ?, description = ?, workspace_id = ?, priority = ?, status = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&next_title)
        .bind(&next_desc)
        .bind(&next_ws)
        .bind(next_priority)
        .bind(next_status.as_str())
        .bind(&now)
        .bind(goal_id)
        .execute(&mut *tx)
        .await?;

        let evt = EventEnvelope::new(
            "goal.updated",
            "goal-svc",
            SourceDomain::Agent,
            goal_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "goal_id": goal_id,
                "status": next_status.as_str(),
                "priority": next_priority,
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "goal.updated".to_string(),
                    target_resource: format!("goal:{goal_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "status": next_status.as_str(),
                        "priority": next_priority,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;
        self.events.publish(evt);

        self.get_goal(goal_id).await
    }

    pub async fn decompose_goal(
        &self,
        goal_id: &str,
        specs: Vec<DecomposeTaskSpec>,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<Vec<TaskRecord>> {
        if specs.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_DECOMPOSITION",
                "at least one subtask specification is required",
            ));
        }
        let goal = self.get_goal(goal_id).await?;
        if matches!(goal.status, GoalStatus::Completed | GoalStatus::Cancelled) {
            return Err(CraftoriaError::conflict(
                "GOAL_CLOSED",
                format!(
                    "cannot add tasks to {} goal '{goal_id}'",
                    goal.status.as_str()
                ),
            ));
        }

        let mut created = Vec::with_capacity(specs.len());
        for spec in specs {
            if spec.prompt.trim().is_empty() {
                return Err(CraftoriaError::validation(
                    "EMPTY_SUBTASK_PROMPT",
                    "decomposed goal task prompt cannot be empty",
                ));
            }
            self.verify_agent_exists(&spec.agent_id).await?;
            let ws_id = spec.workspace_id.or_else(|| goal.workspace_id.clone());
            if let Some(ref wid) = ws_id {
                self.verify_workspace_exists(wid).await?;
            }

            let task = if spec.auto_dispatch {
                self.runtime
                    .submit_task(SubmitTaskInput {
                        agent_id: spec.agent_id,
                        session_id: None,
                        workspace_id: ws_id,
                        goal_id: Some(goal_id.to_string()),
                        prompt: spec.prompt,
                        file_refs: Vec::new(),
                        attachments: Vec::new(),
                        explicit_model_id: None,
                        planning_mode: PlanningMode::Auto,
                        initial_plan: None,
                        max_iterations: None,
                        correlation_id: correlation_id.to_string(),
                        is_subagent: false,
                    })
                    .await?
            } else {
                self.runtime
                    .tasks()
                    .create_task_with_origin(
                        CreateTaskRowInput {
                            session_id: None,
                            agent_id: spec.agent_id,
                            workspace_id: ws_id,
                            goal_id: Some(goal_id.to_string()),
                            parent_task_id: None,
                            correlation_id: correlation_id.to_string(),
                            prompt: spec.prompt,
                            initial_plan: None,
                        },
                        TaskOrigin::default(),
                    )
                    .await?
            };
            created.push(task);
        }

        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "goal.decomposed".to_string(),
                target_resource: format!("goal:{goal_id}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({ "task_count": created.len() }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;

        Ok(created)
    }

    pub async fn delete_goal(
        &self,
        goal_id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let _ = self.get_goal(goal_id).await?;
        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM goals WHERE id = ?")
            .bind(goal_id)
            .execute(&mut *tx)
            .await?;
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "goal.deleted".to_string(),
                    target_resource: format!("goal:{goal_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "goal_id": goal_id }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn hydrate_goal_row(&self, row: sqlx::sqlite::SqliteRow) -> Result<GoalRecord> {
        let goal_id: String = row.get("id");
        let task_rows = sqlx::query(
            r#"
            SELECT id, agent_id, prompt_redacted, status, result_summary, updated_at
            FROM tasks
            WHERE goal_id = ?
            ORDER BY created_at ASC
            "#,
        )
        .bind(&goal_id)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(build_goal_record(row, task_rows))
    }

    async fn verify_workspace_exists(&self, ws_id: &str) -> Result<()> {
        let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM workspaces WHERE id = ?")
            .bind(ws_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if exists.is_none() {
            return Err(CraftoriaError::not_found(
                "WORKSPACE_NOT_FOUND",
                format!("workspace '{ws_id}' not found"),
            ));
        }
        Ok(())
    }

    async fn verify_agent_exists(&self, agent_id: &str) -> Result<()> {
        let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM agents WHERE id = ?")
            .bind(agent_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if exists.is_none() {
            return Err(CraftoriaError::not_found(
                "AGENT_NOT_FOUND",
                format!("agent '{agent_id}' not found"),
            ));
        }
        Ok(())
    }
}

fn build_goal_record(
    row: sqlx::sqlite::SqliteRow,
    task_rows: Vec<sqlx::sqlite::SqliteRow>,
) -> GoalRecord {
    let goal_id: String = row.get("id");
    let status_str: String = row.get("status");
    let status = GoalStatus::parse(&status_str).unwrap_or(GoalStatus::Active);

    let total_tasks = task_rows.len();
    let mut completed_tasks = 0usize;
    let mut failed_tasks = 0usize;
    let mut cancelled_tasks = 0usize;
    let mut blocked_or_waiting_tasks = 0usize;
    let mut running_tasks = 0usize;
    let mut pending_tasks = 0usize;
    let mut tasks = Vec::with_capacity(total_tasks);

    for tr in task_rows {
        let st: String = tr.get("status");
        match TaskStatus::from_db(&st) {
            Some(TaskStatus::Completed) => completed_tasks += 1,
            Some(TaskStatus::Failed) => failed_tasks += 1,
            Some(TaskStatus::Cancelled) => cancelled_tasks += 1,
            Some(
                TaskStatus::AwaitingApproval | TaskStatus::WaitingForInput | TaskStatus::Paused,
            ) => blocked_or_waiting_tasks += 1,
            Some(TaskStatus::Running | TaskStatus::Planning) => running_tasks += 1,
            _ => pending_tasks += 1,
        }
        tasks.push(GoalTaskSummary {
            id: tr.get("id"),
            agent_id: tr.get("agent_id"),
            prompt_redacted: tr.get("prompt_redacted"),
            status: st,
            result_summary: tr.get("result_summary"),
            updated_at: tr.get("updated_at"),
        });
    }

    let progress_percent = if total_tasks == 0 {
        0.0
    } else {
        ((completed_tasks as f64) / (total_tasks as f64) * 100.0).clamp(0.0, 100.0)
    };

    GoalRecord {
        id: goal_id,
        workspace_id: row.get("workspace_id"),
        title: row.get("title"),
        description: row.get("description"),
        priority: row.get("priority"),
        status,
        progress: GoalProgressSummary {
            total_tasks,
            completed_tasks,
            failed_tasks,
            cancelled_tasks,
            blocked_or_waiting_tasks,
            running_tasks,
            pending_tasks,
            progress_percent,
            has_failures: failed_tasks > 0,
            is_blocked: blocked_or_waiting_tasks > 0,
        },
        tasks,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}
