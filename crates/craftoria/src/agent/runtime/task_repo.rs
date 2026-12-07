use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Row, SqliteConnection};

use crate::agent::domain::{ExecutionPlan, TaskEventRecord, TaskRecord};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{AgentStatus, SourceDomain, SubagentRunStatus, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::providers::ProviderMessage;
use crate::security::prompt_guard::contains_suspicious_override;
use crate::security::redaction::SecretRedactor;
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone)]
pub struct CreateTaskRowInput {
    pub session_id: Option<String>,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub goal_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub correlation_id: String,
    pub prompt: String,
    pub initial_plan: Option<ExecutionPlan>,
}

/// Optional automation/causation metadata attached when creating a task (`F1`, `F4`, `F5`).
#[derive(Debug, Clone, Default)]
pub struct TaskOrigin {
    pub scheduled_job_id: Option<String>,
    pub workflow_run_id: Option<String>,
    pub batch_id: Option<String>,
    pub causation_id: Option<String>,
    pub hook_depth: u32,
}

/// Durable execution checkpoint persisted across `F9` pause/resume and `K6` recovery.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskCheckpoint {
    pub in_loop_messages: Vec<ProviderMessage>,
    pub explicit_model_id: Option<String>,
    pub file_refs: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<crate::providers::MediaAttachment>,
    pub max_iterations: Option<u32>,
    pub is_subagent: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecoveryStartupSummary {
    pub paused_task_ids: Vec<String>,
    pub auto_resume_task_ids: Vec<String>,
}

/// Authoritative SQLite repository for `tasks` & `task_events` (`K7`) + startup crash recovery (`K6`).
#[derive(Clone)]
pub struct TaskRepository {
    db: Database,
    events: EventBus,
    redactor: SecretRedactor,
}

impl TaskRepository {
    pub fn new(db: Database, events: EventBus, redactor: SecretRedactor) -> Self {
        Self {
            db,
            events,
            redactor,
        }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub async fn create_task(&self, input: CreateTaskRowInput) -> Result<TaskRecord> {
        self.create_task_with_origin(input, TaskOrigin::default())
            .await
    }

    pub async fn create_task_with_origin(
        &self,
        input: CreateTaskRowInput,
        origin: TaskOrigin,
    ) -> Result<TaskRecord> {
        let mut tx = self.db.begin_write().await?;
        let (record, created_evt) = self.create_task_in_tx(&mut tx, input, origin).await?;
        tx.commit().await?;
        self.events.publish(created_evt);
        Ok(record)
    }

    pub async fn create_task_in_tx(
        &self,
        conn: &mut SqliteConnection,
        input: CreateTaskRowInput,
        origin: TaskOrigin,
    ) -> Result<(TaskRecord, EventEnvelope)> {
        let id = format!("tsk_{}", new_id());
        let now = now_utc_iso();
        let prompt_redacted = self.redactor.redact_str(&input.prompt);
        let plan_str = input
            .initial_plan
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::Internal(format!("serialize plan: {e}")))?;

        let created_evt = EventEnvelope::new(
            "task.created",
            "agent-runtime",
            SourceDomain::Agent,
            id.clone(),
            input.correlation_id.clone(),
            origin.causation_id.clone(),
            serde_json::json!({
                "task_id": id,
                "session_id": input.session_id,
                "agent_id": input.agent_id,
                "workspace_id": input.workspace_id,
                "scheduled_job_id": origin.scheduled_job_id,
                "workflow_run_id": origin.workflow_run_id,
                "hook_depth": origin.hook_depth,
                "status": "CREATED",
            }),
        );

        let res = sqlx::query(
            r#"
            INSERT INTO tasks (
                id, session_id, agent_id, workspace_id, goal_id, workflow_run_id, batch_id,
                scheduled_job_id, parent_task_id, correlation_id, causation_id, hook_depth,
                prompt_redacted, plan_json, status, iteration_count, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'CREATED', 0, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.session_id)
        .bind(&input.agent_id)
        .bind(&input.workspace_id)
        .bind(&input.goal_id)
        .bind(&origin.workflow_run_id)
        .bind(&origin.batch_id)
        .bind(&origin.scheduled_job_id)
        .bind(&input.parent_task_id)
        .bind(&input.correlation_id)
        .bind(&origin.causation_id)
        .bind(origin.hook_depth as i64)
        .bind(&prompt_redacted)
        .bind(&plan_str)
        .bind(&now)
        .bind(&now)
        .execute(&mut *conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("FOREIGN KEY")
        {
            return Err(CraftoriaError::validation(
                "INVALID_TASK_REFERENCE",
                "referenced agent_id, session_id, or workspace_id does not exist",
            ));
        }
        res?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, causation_id, created_at
            ) VALUES (?, ?, 0, 'task.created', NULL, 'CREATED', ?, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(&id)
        .bind(serde_json::json!({ "agent_id": input.agent_id }).to_string())
        .bind(&input.correlation_id)
        .bind(&origin.causation_id)
        .bind(&now)
        .execute(&mut *conn)
        .await?;

        insert_outbox_event(&mut *conn, &created_evt).await?;

        let record = TaskRecord {
            id,
            session_id: input.session_id,
            agent_id: input.agent_id,
            workspace_id: input.workspace_id,
            goal_id: input.goal_id,
            workflow_run_id: origin.workflow_run_id,
            scheduled_job_id: origin.scheduled_job_id,
            parent_task_id: input.parent_task_id,
            correlation_id: input.correlation_id,
            causation_id: origin.causation_id,
            hook_depth: origin.hook_depth,
            prompt_redacted,
            plan_json: input.initial_plan,
            status: TaskStatus::Created,
            iteration_count: 0,
            result_summary: None,
            error_json: None,
            created_at: now.clone(),
            updated_at: now,
            completed_at: None,
        };

        Ok((record, created_evt))
    }

    /// Atomically validate and commit a `tasks.status` transition + `task_events` row (`FR-K7-001`).
    #[allow(clippy::too_many_arguments)]
    pub async fn transition_status(
        &self,
        task_id: &str,
        to_status: TaskStatus,
        event_type: &str,
        payload: Value,
        correlation_id: &str,
        causation_id: Option<&str>,
        result_summary: Option<&str>,
        error_json: Option<&Value>,
    ) -> Result<TaskRecord> {
        let now = now_utc_iso();
        let scrubbed_summary = result_summary.map(|s| self.redactor.redact_str(s));
        let scrubbed_error = error_json.map(|v| self.redactor.redact_json(v));
        let scrubbed_payload = self.redactor.redact_json(&payload);

        let err_str = scrubbed_error
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::Internal(format!("serialize error_json: {e}")))?;
        let payload_str = serde_json::to_string(&scrubbed_payload)
            .map_err(|e| CraftoriaError::Internal(format!("serialize event payload: {e}")))?;

        let completed_at = if to_status.is_terminal() {
            Some(now.clone())
        } else {
            None
        };

        let mut tx = self.db.begin_write().await?;

        let current_row = sqlx::query(
            "SELECT status, causation_id, hook_depth, scheduled_job_id, workflow_run_id, session_id, agent_id FROM tasks WHERE id = ?",
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found("TASK_NOT_FOUND", format!("task '{task_id}' not found"))
        })?;

        let current_str: String = current_row.get("status");
        let row_causation_id: Option<String> = current_row.get("causation_id");
        let row_hook_depth: u32 = current_row.get::<i64, _>("hook_depth").max(0) as u32;
        let row_job_id: Option<String> = current_row.get("scheduled_job_id");
        let row_workflow_run_id: Option<String> = current_row.get("workflow_run_id");
        let row_session_id: Option<String> = current_row.get("session_id");
        let row_agent_id: String = current_row.get("agent_id");
        let agent_id = row_agent_id.clone();
        let effective_causation = causation_id.map(str::to_string).or(row_causation_id);
        let current = TaskStatus::from_db(&current_str).ok_or_else(|| {
            CraftoriaError::Internal(format!("corrupt task status '{current_str}'"))
        })?;

        if !current.can_transition_to(to_status) {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!(
                    "cannot transition task '{task_id}' from {} to {}",
                    current.as_str(),
                    to_status.as_str()
                ),
            ));
        }

        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            UPDATE tasks
            SET status = ?,
                result_summary = COALESCE(?, result_summary),
                error_json = CASE WHEN ? THEN ? ELSE error_json END,
                completed_at = COALESCE(?, completed_at),
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(to_status.as_str())
        .bind(&scrubbed_summary)
        .bind(error_json.is_some())
        .bind(&err_str)
        .bind(&completed_at)
        .bind(&now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, causation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(task_id)
        .bind(next_seq.0)
        .bind(event_type)
        .bind(current.as_str())
        .bind(to_status.as_str())
        .bind(&payload_str)
        .bind(correlation_id)
        .bind(&effective_causation)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let envelope = EventEnvelope::new(
            event_type,
            "agent-runtime",
            SourceDomain::Agent,
            task_id.to_string(),
            correlation_id.to_string(),
            effective_causation.clone(),
            serde_json::json!({
                "task_id": task_id,
                "agent_id": row_agent_id,
                "session_id": row_session_id,
                "scheduled_job_id": row_job_id,
                "workflow_run_id": row_workflow_run_id,
                "hook_depth": row_hook_depth,
                "from_status": current.as_str(),
                "status": to_status.as_str(),
                "details": scrubbed_payload,
            }),
        );
        insert_outbox_event(&mut tx, &envelope).await?;

        // Synchronize `subagent_runs` lifecycle (`E7`), `E6` returned report/error, and `subagent.*` events atomically.
        let mut subagent_evt: Option<EventEnvelope> = None;
        let sub_row = sqlx::query(
            r#"
            SELECT id, parent_task_id, parent_agent_id, child_agent_id, root_correlation_id, status
            FROM subagent_runs
            WHERE child_task_id = ?
            "#,
        )
        .bind(task_id)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some(sr) = sub_row {
            let run_id: String = sr.get("id");
            let parent_task_id: String = sr.get("parent_task_id");
            let parent_agent_id: String = sr.get("parent_agent_id");
            let child_agent_id: String = sr.get("child_agent_id");
            let root_corr_id: String = sr.get("root_correlation_id");
            let cur_sub_str: String = sr.get("status");
            let cur_sub =
                SubagentRunStatus::from_db(&cur_sub_str).unwrap_or(SubagentRunStatus::Created);
            let next_sub = SubagentRunStatus::from_task_status(to_status);

            let is_retry_reset = current == TaskStatus::Failed && to_status == TaskStatus::Planning;
            if (!cur_sub.is_terminal() || is_retry_reset) && cur_sub != next_sub {
                let sub_result: Option<String> = match to_status {
                    TaskStatus::Completed => scrubbed_summary.clone(),
                    TaskStatus::Failed => scrubbed_error
                        .as_ref()
                        .and_then(|v| {
                            v.get("message")
                                .and_then(|m| m.as_str())
                                .map(str::to_string)
                        })
                        .or_else(|| scrubbed_error.as_ref().map(|v| v.to_string())),
                    TaskStatus::Cancelled => scrubbed_summary
                        .clone()
                        .or_else(|| Some("cancelled".to_string())),
                    _ => None,
                };
                let sub_completed_at = if next_sub.is_terminal() {
                    Some(now.clone())
                } else {
                    None
                };

                sqlx::query(
                    r#"
                    UPDATE subagent_runs
                    SET status = ?,
                        result_summary = CASE WHEN ? THEN NULL ELSE COALESCE(?, result_summary) END,
                        completed_at = CASE WHEN ? THEN NULL ELSE COALESCE(?, completed_at) END
                    WHERE id = ?
                    "#,
                )
                .bind(next_sub.as_str())
                .bind(is_retry_reset)
                .bind(&sub_result)
                .bind(is_retry_reset)
                .bind(&sub_completed_at)
                .bind(&run_id)
                .execute(&mut *tx)
                .await?;

                let mut is_untrusted = false;
                if matches!(
                    next_sub,
                    SubagentRunStatus::Completed | SubagentRunStatus::Failed
                ) {
                    let untrusted_tool_count: (i64,) = sqlx::query_as(
                        r#"
                        SELECT COUNT(*)
                        FROM tool_executions te
                        INNER JOIN tools t ON t.id = te.tool_id
                        WHERE te.task_id = ?
                          AND COALESCE(json_extract(t.config_json, '$.untrusted_output'), 0) = 1
                        "#,
                    )
                    .bind(task_id)
                    .fetch_one(&mut *tx)
                    .await?;

                    let untrusted_msg_count: (i64,) = sqlx::query_as(
                        r#"
                        SELECT COUNT(*)
                        FROM agent_messages
                        WHERE (parent_task_id = ? OR subagent_run_id = ?)
                          AND is_untrusted = 1
                        "#,
                    )
                    .bind(task_id)
                    .bind(&run_id)
                    .fetch_one(&mut *tx)
                    .await?;

                    let report_text = sub_result
                        .clone()
                        .unwrap_or_else(|| next_sub.as_str().to_string());
                    is_untrusted = untrusted_tool_count.0 > 0
                        || untrusted_msg_count.0 > 0
                        || report_text.contains("<<<CRAFTORIA_UNTRUSTED_CONTENT")
                        || contains_suspicious_override(&report_text);

                    let brief_msg_id: Option<(String,)> = sqlx::query_as(
                        r#"
                        SELECT id FROM agent_messages
                        WHERE subagent_run_id = ? AND direction = 'parent_to_child'
                        ORDER BY created_at ASC LIMIT 1
                        "#,
                    )
                    .bind(&run_id)
                    .fetch_optional(&mut *tx)
                    .await?;

                    let msg_type = if next_sub == SubagentRunStatus::Completed {
                        "report"
                    } else {
                        "error"
                    };
                    let msg_id = format!("amsg_{}", new_id());
                    sqlx::query(
                        r#"
                        INSERT INTO agent_messages (
                            id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id,
                            direction, message_type, content_redacted, is_untrusted,
                            correlation_id, causation_id, created_at
                        ) VALUES (?, ?, ?, ?, ?, 'child_to_parent', ?, ?, ?, ?, ?, ?)
                        "#,
                    )
                    .bind(&msg_id)
                    .bind(&parent_task_id)
                    .bind(&run_id)
                    .bind(&child_agent_id)
                    .bind(&parent_agent_id)
                    .bind(msg_type)
                    .bind(self.redactor.redact_str(&report_text))
                    .bind(if is_untrusted { 1i64 } else { 0i64 })
                    .bind(&root_corr_id)
                    .bind(brief_msg_id.map(|r| r.0))
                    .bind(&now)
                    .execute(&mut *tx)
                    .await?;

                    let parent_next_seq: (i64,) = sqlx::query_as(
                        "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
                    )
                    .bind(&parent_task_id)
                    .fetch_one(&mut *tx)
                    .await?;

                    let parent_ev_name = if next_sub == SubagentRunStatus::Completed {
                        "subagent.completed"
                    } else {
                        "subagent.failed"
                    };
                    sqlx::query(
                        r#"
                        INSERT INTO task_events (
                            id, task_id, seq_no, event_type, from_status, to_status,
                            payload_json, correlation_id, causation_id, created_at
                        ) VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?)
                        "#,
                    )
                    .bind(format!("te_{}", new_id()))
                    .bind(&parent_task_id)
                    .bind(parent_next_seq.0)
                    .bind(parent_ev_name)
                    .bind(
                        serde_json::json!({
                            "subagent_run_id": run_id,
                            "child_task_id": task_id,
                            "message_id": msg_id,
                            "status": next_sub.as_str(),
                            "is_untrusted": is_untrusted,
                        })
                        .to_string(),
                    )
                    .bind(&root_corr_id)
                    .bind(causation_id)
                    .bind(&now)
                    .execute(&mut *tx)
                    .await?;
                }

                let ev_name = match next_sub {
                    SubagentRunStatus::Completed => "subagent.completed",
                    SubagentRunStatus::Failed => "subagent.failed",
                    _ => "subagent.status_changed",
                };
                let s_evt = EventEnvelope::new(
                    ev_name,
                    "orchestrator",
                    SourceDomain::Agent,
                    run_id.clone(),
                    root_corr_id,
                    causation_id.map(str::to_string),
                    serde_json::json!({
                        "subagent_run_id": run_id,
                        "parent_task_id": parent_task_id,
                        "child_task_id": task_id,
                        "child_agent_id": child_agent_id,
                        "from_status": cur_sub.as_str(),
                        "status": next_sub.as_str(),
                        "result_summary": sub_result,
                        "is_untrusted": is_untrusted,
                    }),
                );
                insert_outbox_event(&mut tx, &s_evt).await?;
                subagent_evt = Some(s_evt);
            }
        }

        // Synchronize `agents.status` atomically within the same SQLite transaction (`E5`, `E7`)
        // so task status readers never observe stale agent runtime status.
        let mut agent_evt: Option<EventEnvelope> = None;
        if let Some((prev_agent_status, enabled_int)) =
            sqlx::query_as::<_, (String, i64)>("SELECT status, enabled FROM agents WHERE id = ?")
                .bind(&agent_id)
                .fetch_optional(&mut *tx)
                .await?
        {
            let other_running: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND id != ? AND status IN ('PLANNING', 'RUNNING')",
            )
            .bind(&agent_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
            let other_waiting: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND id != ? AND status IN ('AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
            )
            .bind(&agent_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
            let other_paused: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND id != ? AND status = 'PAUSED'",
            )
            .bind(&agent_id)
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;

            let target_agent_status = match to_status {
                TaskStatus::Created => None,
                TaskStatus::Planning | TaskStatus::Running => Some(AgentStatus::Running),
                TaskStatus::AwaitingApproval | TaskStatus::WaitingForInput => {
                    if other_running.0 > 0 {
                        Some(AgentStatus::Running)
                    } else {
                        Some(AgentStatus::Waiting)
                    }
                }
                TaskStatus::Paused => {
                    if other_running.0 > 0 {
                        Some(AgentStatus::Running)
                    } else if other_waiting.0 > 0 {
                        Some(AgentStatus::Waiting)
                    } else {
                        Some(AgentStatus::Paused)
                    }
                }
                TaskStatus::Failed => {
                    if other_running.0 > 0 {
                        Some(AgentStatus::Running)
                    } else if other_waiting.0 > 0 {
                        Some(AgentStatus::Waiting)
                    } else if other_paused.0 > 0 {
                        Some(AgentStatus::Paused)
                    } else {
                        Some(AgentStatus::Failed)
                    }
                }
                TaskStatus::Completed | TaskStatus::Cancelled => {
                    if other_running.0 > 0 {
                        Some(AgentStatus::Running)
                    } else if other_waiting.0 > 0 {
                        Some(AgentStatus::Waiting)
                    } else if other_paused.0 > 0 {
                        Some(AgentStatus::Paused)
                    } else if enabled_int == 0 {
                        Some(AgentStatus::Disabled)
                    } else {
                        Some(AgentStatus::Idle)
                    }
                }
            };

            if let Some(next_agent_status) = target_agent_status
                && prev_agent_status != next_agent_status.as_str()
            {
                sqlx::query("UPDATE agents SET status = ?, updated_at = ? WHERE id = ?")
                    .bind(next_agent_status.as_str())
                    .bind(&now)
                    .bind(&agent_id)
                    .execute(&mut *tx)
                    .await?;

                let a_evt = EventEnvelope::new(
                    "agent.status_changed",
                    "agent-runtime",
                    SourceDomain::Agent,
                    agent_id.clone(),
                    correlation_id.to_string(),
                    Some(envelope.event_id.clone()),
                    serde_json::json!({
                        "agent_id": agent_id,
                        "from_status": prev_agent_status,
                        "status": next_agent_status.as_str(),
                    }),
                );
                insert_outbox_event(&mut tx, &a_evt).await?;
                agent_evt = Some(a_evt);
            }
        }

        let mut extra_events: Vec<EventEnvelope> = Vec::new();
        if let Some(ref wf_run_id) = row_workflow_run_id
            && matches!(
                to_status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
            )
        {
            let wf_meta: Option<(String, Option<String>)> = sqlx::query_as(
                r#"
                SELECT wr.trigger_source, w.definition_json
                FROM workflow_runs wr
                JOIN workflows w ON w.id = wr.workflow_id
                WHERE wr.id = ?
                "#,
            )
            .bind(wf_run_id)
            .fetch_optional(&mut *tx)
            .await?;

            let single_step_triggered = match wf_meta {
                Some((ref trig, Some(ref def_str))) if trig != "manual" => {
                    let step_count = serde_json::from_str::<Value>(def_str)
                        .ok()
                        .and_then(|v| v.get("steps").and_then(Value::as_array).map(|a| a.len()))
                        .unwrap_or(0);
                    step_count <= 1
                }
                Some((ref trig, None)) if trig != "manual" => true,
                _ => false,
            };

            if single_step_triggered {
                let wf_status = match to_status {
                    TaskStatus::Completed => "completed",
                    TaskStatus::Failed => "failed",
                    _ => "cancelled",
                };
                sqlx::query("UPDATE workflow_runs SET status = ?, completed_at = ? WHERE id = ?")
                    .bind(wf_status)
                    .bind(&now)
                    .bind(wf_run_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        if let Some(ref job_id) = row_job_id
            && matches!(
                to_status,
                TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::Paused
                    | TaskStatus::Running
            )
        {
            if to_status == TaskStatus::Completed {
                sqlx::query(
                    "UPDATE scheduled_jobs SET retry_count = 0, updated_at = ? WHERE id = ?",
                )
                .bind(&now)
                .bind(job_id)
                .execute(&mut *tx)
                .await?;
            } else if to_status == TaskStatus::Failed {
                sqlx::query(
                    "UPDATE scheduled_jobs SET retry_count = retry_count + 1, updated_at = ? WHERE id = ?",
                )
                .bind(&now)
                .bind(job_id)
                .execute(&mut *tx)
                .await?;
            }

            if matches!(to_status, TaskStatus::Completed | TaskStatus::Failed) {
                let job_evt_name = if to_status == TaskStatus::Completed {
                    "job.completed"
                } else {
                    "job.failed"
                };
                let job_evt = EventEnvelope::new(
                    job_evt_name,
                    "scheduler",
                    SourceDomain::Agent,
                    job_id.clone(),
                    correlation_id.to_string(),
                    Some(envelope.event_id.clone()),
                    serde_json::json!({
                        "job_id": job_id,
                        "task_id": task_id,
                        "status": to_status.as_str(),
                    }),
                );
                insert_outbox_event(&mut tx, &job_evt).await?;
                extra_events.push(job_evt);
            }
        }

        if matches!(to_status, TaskStatus::Completed | TaskStatus::Failed)
            && (row_job_id.is_some() || (row_session_id.is_none() && row_hook_depth == 0))
        {
            let (sev, title, body) = if to_status == TaskStatus::Completed {
                (
                    "info",
                    "Background task completed",
                    scrubbed_summary
                        .clone()
                        .unwrap_or_else(|| format!("Task {task_id} completed")),
                )
            } else {
                (
                    "error",
                    "Background task failed",
                    err_str
                        .clone()
                        .unwrap_or_else(|| format!("Task {task_id} failed")),
                )
            };
            let notif_id = format!("ntf_{}", new_id());
            sqlx::query(
                "INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at) VALUES (?, 'task', ?, ?, ?, ?, ?)",
            )
            .bind(&notif_id)
            .bind(sev)
            .bind(title)
            .bind(&body)
            .bind(task_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            let notif_evt = EventEnvelope::new(
                "notification.created",
                "notify-svc",
                SourceDomain::Infra,
                notif_id.clone(),
                correlation_id.to_string(),
                Some(envelope.event_id.clone()),
                serde_json::json!({
                    "notification_id": notif_id,
                    "category": "task",
                    "severity": sev,
                    "title": title,
                    "target_ref": task_id,
                    "hook_depth": row_hook_depth,
                }),
            );
            insert_outbox_event(&mut tx, &notif_evt).await?;
            extra_events.push(notif_evt);
        }

        tx.commit().await?;

        self.events.publish(envelope);
        for evt in extra_events {
            self.events.publish(evt);
        }
        if let Some(s_evt) = subagent_evt {
            self.events.publish(s_evt);
        }
        if let Some(a_evt) = agent_evt {
            self.events.publish(a_evt);
        }

        self.get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task disappeared"))
    }

    pub async fn increment_iteration(&self, task_id: &str) -> Result<u32> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE tasks SET iteration_count = iteration_count + 1, updated_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
        let count: (i64,) = sqlx::query_as("SELECT iteration_count FROM tasks WHERE id = ?")
            .bind(task_id)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(count.0 as u32)
    }

    pub async fn save_plan(
        &self,
        task_id: &str,
        plan: &ExecutionPlan,
        event_type: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let plan_json_val = serde_json::to_value(plan)
            .map_err(|e| CraftoriaError::Internal(format!("serialize plan: {e}")))?;
        let scrubbed_plan = self.redactor.redact_json(&plan_json_val);
        let plan_str = serde_json::to_string(&scrubbed_plan)
            .map_err(|e| CraftoriaError::Internal(format!("serialize plan: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query("UPDATE tasks SET plan_json = ?, updated_at = ? WHERE id = ?")
            .bind(&plan_str)
            .bind(&now)
            .bind(task_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, created_at
            ) VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(task_id)
        .bind(next_seq.0)
        .bind(event_type)
        .bind(&plan_str)
        .bind(correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        self.events.publish(EventEnvelope::new(
            "task.progress_updated",
            "agent-runtime",
            SourceDomain::Agent,
            task_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "task_id": task_id,
                "event_type": event_type,
                "plan": scrubbed_plan,
            }),
        ));

        Ok(())
    }

    pub async fn append_event(
        &self,
        task_id: &str,
        event_type: &str,
        payload: Value,
        correlation_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let scrubbed = self.redactor.redact_json(&payload);
        let payload_str = serde_json::to_string(&scrubbed)
            .map_err(|e| CraftoriaError::Internal(format!("serialize payload: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, created_at
            ) VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(task_id)
        .bind(next_seq.0)
        .bind(event_type)
        .bind(&payload_str)
        .bind(correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn save_checkpoint(&self, task_id: &str, checkpoint: &TaskCheckpoint) -> Result<()> {
        let now = now_utc_iso();
        let val = serde_json::to_value(checkpoint)
            .map_err(|e| CraftoriaError::Internal(format!("serialize checkpoint: {e}")))?;
        let scrubbed = self.redactor.redact_json(&val);
        let ckpt_str = serde_json::to_string(&scrubbed)
            .map_err(|e| CraftoriaError::Internal(format!("serialize checkpoint: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE tasks SET checkpoint_json = ?, updated_at = ? WHERE id = ?")
            .bind(&ckpt_str)
            .bind(&now)
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn load_checkpoint(&self, task_id: &str) -> Result<Option<TaskCheckpoint>> {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("SELECT checkpoint_json FROM tasks WHERE id = ?")
                .bind(task_id)
                .fetch_optional(self.db.read_pool())
                .await?;
        let Some((Some(raw),)) = row else {
            return Ok(None);
        };
        let ckpt: TaskCheckpoint = serde_json::from_str(&raw)
            .map_err(|e| CraftoriaError::Internal(format!("corrupt task checkpoint_json: {e}")))?;
        Ok(Some(ckpt))
    }

    pub async fn clear_error_for_retry(&self, task_id: &str) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE tasks SET error_json = NULL, completed_at = NULL, updated_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_latest_session_task_by_statuses(
        &self,
        session_id: &str,
        statuses: &[TaskStatus],
    ) -> Result<Option<TaskRecord>> {
        if statuses.is_empty() {
            return Ok(None);
        }
        let mut qb = sqlx::QueryBuilder::new("SELECT * FROM tasks WHERE session_id = ");
        qb.push_bind(session_id);
        qb.push(" AND status IN (");
        let mut sep = qb.separated(", ");
        for st in statuses {
            sep.push_bind(st.as_str());
        }
        qb.push(") ORDER BY updated_at DESC, created_at DESC LIMIT 1");
        let row = qb.build().fetch_optional(self.db.read_pool()).await?;
        Ok(row.map(row_to_task))
    }

    /// Wait efficiently for a spawned task to reach any terminal state (`COMPLETED`, `FAILED`,
    /// `CANCELLED`) or return `None` if cancelled via `cancel`.
    pub async fn wait_for_terminal(
        &self,
        task_id: &str,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Option<TaskRecord>> {
        let mut rx = self.events.subscribe();
        loop {
            if let Some(t) = self.get_task(task_id).await?
                && t.status.is_terminal()
            {
                return Ok(Some(t));
            }
            if cancel.is_cancelled() {
                return Ok(None);
            }
            tokio::select! {
                _ = cancel.cancelled() => return Ok(None),
                evt = rx.recv() => {
                    if let Ok(env) = evt
                        && env.aggregate_id == task_id
                        && matches!(env.event_type.as_str(), "task.completed" | "task.failed" | "task.cancelled")
                    {
                        if let Some(t) = self.get_task(task_id).await?
                            && t.status.is_terminal()
                        {
                            return Ok(Some(t));
                        }
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
            }
        }
    }

    pub async fn get_task(&self, task_id: &str) -> Result<Option<TaskRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, session_id, agent_id, workspace_id, goal_id, workflow_run_id,
                   scheduled_job_id, parent_task_id, correlation_id, causation_id, hook_depth,
                   prompt_redacted, plan_json, status, iteration_count,
                   result_summary, error_json, created_at, updated_at, completed_at
            FROM tasks WHERE id = ?
            "#,
        )
        .bind(task_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_task))
    }

    pub async fn list_tasks(
        &self,
        status: Option<TaskStatus>,
        agent_id: Option<&str>,
        workspace_id: Option<&str>,
        session_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaskRecord>> {
        let status_str = status.map(|s| s.as_str().to_string());
        let capped = limit.clamp(1, 100) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, session_id, agent_id, workspace_id, goal_id, workflow_run_id,
                   scheduled_job_id, parent_task_id, correlation_id, causation_id, hook_depth,
                   prompt_redacted, plan_json, status, iteration_count,
                   result_summary, error_json, created_at, updated_at, completed_at
            FROM tasks
            WHERE (? IS NULL OR status = ?)
              AND (? IS NULL OR agent_id = ?)
              AND (? IS NULL OR workspace_id = ?)
              AND (? IS NULL OR session_id = ?)
            ORDER BY created_at DESC
            LIMIT ?
            "#,
        )
        .bind(&status_str)
        .bind(&status_str)
        .bind(agent_id)
        .bind(agent_id)
        .bind(workspace_id)
        .bind(workspace_id)
        .bind(session_id)
        .bind(session_id)
        .bind(capped)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_task).collect())
    }

    pub async fn list_task_events(
        &self,
        task_id: &str,
        after_seq: Option<i64>,
        limit: usize,
    ) -> Result<Vec<TaskEventRecord>> {
        let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM tasks WHERE id = ?")
            .bind(task_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if exists.is_none() {
            return Err(CraftoriaError::not_found(
                "TASK_NOT_FOUND",
                format!("task '{task_id}' not found"),
            ));
        }

        let capped = limit.clamp(1, 500) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, seq_no, event_type, from_status, to_status,
                   payload_json, correlation_id, causation_id, created_at
            FROM task_events
            WHERE task_id = ? AND (? IS NULL OR seq_no > ?)
            ORDER BY seq_no ASC
            LIMIT ?
            "#,
        )
        .bind(task_id)
        .bind(after_seq)
        .bind(after_seq)
        .bind(capped)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let p_str: String = r.get("payload_json");
                TaskEventRecord {
                    id: r.get("id"),
                    task_id: r.get("task_id"),
                    seq_no: r.get("seq_no"),
                    event_type: r.get("event_type"),
                    from_status: r.get("from_status"),
                    to_status: r.get("to_status"),
                    payload_json: serde_json::from_str(&p_str).unwrap_or(serde_json::json!({})),
                    correlation_id: r.get("correlation_id"),
                    causation_id: r.get("causation_id"),
                    created_at: r.get("created_at"),
                }
            })
            .collect())
    }

    /// Startup crash recovery (`K6`, `AC-K6-001`):
    /// - Orphaned `CREATED` / `PLANNING` / `RUNNING` tasks transition cleanly to `PAUSED` (never `COMPLETED`).
    /// - `AWAITING_APPROVAL` and `WAITING_FOR_INPUT` remain intact for user action.
    /// - Stale `tool_executions` stuck in `running` transition to `failed`.
    pub async fn recover_interrupted_on_startup(&self) -> Result<usize> {
        let summary = self
            .recover_interrupted_on_startup_with_policy("pause")
            .await?;
        Ok(summary.paused_task_ids.len() + summary.auto_resume_task_ids.len())
    }

    /// Startup crash recovery supporting `pause` and `auto_resume_safe` recovery policies (`FR-K6-002`).
    pub async fn recover_interrupted_on_startup_with_policy(
        &self,
        policy: &str,
    ) -> Result<RecoveryStartupSummary> {
        let rows = sqlx::query(
            "SELECT id, status, correlation_id, parent_task_id, checkpoint_json FROM tasks WHERE status IN ('CREATED', 'PLANNING', 'RUNNING') ORDER BY created_at ASC",
        )
        .fetch_all(self.db.read_pool())
        .await?;

        let now = now_utc_iso();
        let auto_resume_safe = policy.trim().eq_ignore_ascii_case("auto_resume_safe");
        let mut paused_task_ids = Vec::new();
        let mut auto_resume_task_ids = Vec::new();
        let mut emitted_recovery_events = Vec::new();

        if !rows.is_empty() {
            let mut tx = self.db.begin_write().await?;
            for row in rows {
                let task_id: String = row.get("id");
                let from_status: String = row.get("status");
                let corr_id: String = row.get("correlation_id");
                let parent_task_id: Option<String> = row.get("parent_task_id");
                let has_checkpoint: Option<String> = row.get("checkpoint_json");

                let pending_approvals: (i64,) = sqlx::query_as(
                    "SELECT COUNT(*) FROM approvals WHERE task_id = ? AND status = 'pending'",
                )
                .bind(&task_id)
                .fetch_one(&mut *tx)
                .await?;

                let next_seq: (i64,) = sqlx::query_as(
                    "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
                )
                .bind(&task_id)
                .fetch_one(&mut *tx)
                .await?;

                sqlx::query("UPDATE tasks SET status = 'PAUSED', updated_at = ? WHERE id = ?")
                    .bind(&now)
                    .bind(&task_id)
                    .execute(&mut *tx)
                    .await?;

                let eligible_auto_resume = auto_resume_safe
                    && parent_task_id.is_none()
                    && has_checkpoint
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty())
                    && pending_approvals.0 == 0;

                sqlx::query(
                    r#"
                    INSERT INTO task_events (
                        id, task_id, seq_no, event_type, from_status, to_status,
                        payload_json, correlation_id, created_at
                    ) VALUES (?, ?, ?, 'task.recovered_paused', ?, 'PAUSED', ?, ?, ?)
                    "#,
                )
                .bind(format!("te_{}", new_id()))
                .bind(&task_id)
                .bind(next_seq.0)
                .bind(&from_status)
                .bind(
                    serde_json::json!({
                        "reason": "unclean_shutdown_detected",
                        "policy": if eligible_auto_resume { "auto_resume_safe" } else { "pause" },
                    })
                    .to_string(),
                )
                .bind(&corr_id)
                .bind(&now)
                .execute(&mut *tx)
                .await?;

                let rec_evt = EventEnvelope::new(
                    "system.task_recovered",
                    "observability",
                    SourceDomain::Infra,
                    task_id.clone(),
                    corr_id.clone(),
                    None,
                    serde_json::json!({
                        "task_id": task_id,
                        "from_status": from_status,
                        "to_status": "PAUSED",
                        "auto_resume_queued": eligible_auto_resume,
                    }),
                );
                insert_outbox_event(&mut tx, &rec_evt).await?;
                emitted_recovery_events.push(rec_evt);

                if eligible_auto_resume {
                    auto_resume_task_ids.push(task_id);
                } else {
                    paused_task_ids.push(task_id);
                }
            }

            tx.commit().await?;
        }

        // Always recover orphaned running tool executions, stuck running agents,
        // active workflow runs, and running batches on startup even if `tasks` had no
        // CREATED/PLANNING/RUNNING rows (e.g. task crashed after terminal write or while
        // awaiting approval / driving a workflow/batch) (`F-07`, `K6`).
        {
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                "UPDATE tool_executions SET status = 'failed', error_text = 'interrupted by backend restart' WHERE status = 'running'",
            )
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE agents SET status = 'idle', updated_at = ? WHERE status = 'running' AND enabled = 1",
            )
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            let interrupted_err = serde_json::json!({
                "code": "WORKFLOW_INTERRUPTED_BY_RESTART",
                "message": "workflow run interrupted by backend restart"
            })
            .to_string();
            sqlx::query(
                "UPDATE workflow_runs SET status = 'failed', error_json = COALESCE(error_json, ?), completed_at = COALESCE(completed_at, ?), pending_approval_id = NULL WHERE status IN ('running', 'awaiting_approval')",
            )
            .bind(&interrupted_err)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE batches SET status = 'paused', paused_reason = COALESCE(paused_reason, 'interrupted by backend restart') WHERE status = 'running'",
            )
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
        }

        for evt in emitted_recovery_events {
            self.events.publish(evt);
        }

        // Reconcile `subagent_runs` on K6 startup crash recovery (`E9` orphaned child check),
        // even if parent was already terminal before restart.
        let active_subs = sqlx::query(
            r#"
            SELECT sr.id, sr.child_task_id, pt.status AS parent_status
            FROM subagent_runs sr
            INNER JOIN tasks pt ON pt.id = sr.parent_task_id
            WHERE sr.status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL')
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        if !active_subs.is_empty() {
            let mut tx = self.db.begin_write().await?;
            for sr in active_subs {
                let run_id: String = sr.get("id");
                let child_task_id: String = sr.get("child_task_id");
                let parent_status: String = sr.get("parent_status");
                if parent_status == "CANCELLED" || parent_status == "FAILED" {
                    sqlx::query(
                        "UPDATE tasks SET status = 'CANCELLED', completed_at = ?, updated_at = ? WHERE id = ? AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED')",
                    )
                    .bind(&now)
                    .bind(&now)
                    .bind(&child_task_id)
                    .execute(&mut *tx)
                    .await?;
                    sqlx::query(
                        "UPDATE subagent_runs SET status = 'CANCELLED', completed_at = ? WHERE id = ?",
                    )
                    .bind(&now)
                    .bind(&run_id)
                    .execute(&mut *tx)
                    .await?;
                } else {
                    sqlx::query(
                        "UPDATE subagent_runs SET status = 'PAUSED' WHERE id = ? AND status IN ('CREATED', 'RUNNING')",
                    )
                    .bind(&run_id)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            tx.commit().await?;
        }

        Ok(RecoveryStartupSummary {
            paused_task_ids,
            auto_resume_task_ids,
        })
    }
}

fn row_to_task(r: sqlx::sqlite::SqliteRow) -> TaskRecord {
    let plan_str: Option<String> = r.get("plan_json");
    let err_str: Option<String> = r.get("error_json");
    let status_str: String = r.get("status");

    TaskRecord {
        id: r.get("id"),
        session_id: r.get("session_id"),
        agent_id: r.get("agent_id"),
        workspace_id: r.get("workspace_id"),
        goal_id: r.get("goal_id"),
        workflow_run_id: r.get("workflow_run_id"),
        scheduled_job_id: r.get("scheduled_job_id"),
        parent_task_id: r.get("parent_task_id"),
        correlation_id: r.get("correlation_id"),
        causation_id: r.get("causation_id"),
        hook_depth: r.get::<i64, _>("hook_depth").max(0) as u32,
        prompt_redacted: r.get("prompt_redacted"),
        plan_json: plan_str.and_then(|s| serde_json::from_str(&s).ok()),
        status: TaskStatus::from_db(&status_str).unwrap_or(TaskStatus::Failed),
        iteration_count: r.get::<i64, _>("iteration_count") as u32,
        result_summary: r.get("result_summary"),
        error_json: err_str.and_then(|s| serde_json::from_str(&s).ok()),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
        completed_at: r.get("completed_at"),
    }
}
