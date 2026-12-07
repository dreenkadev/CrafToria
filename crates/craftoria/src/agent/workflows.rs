use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::Row;
use tokio::sync::RwLock;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::agent::runtime::task_repo::CreateTaskRowInput;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode, TaskOrigin};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::approvals::{ApprovalDecision, ApprovalService};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepType {
    #[default]
    AgentTask,
    ApprovalGate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StepErrorPolicy {
    #[default]
    Fail,
    Continue,
    Fallback,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepCondition {
    pub step_id: String,
    #[serde(default)]
    pub equals: Option<Value>,
    #[serde(default)]
    pub contains: Option<String>,
    #[serde(default)]
    pub not_empty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStepDefinition {
    pub id: String,
    #[serde(default)]
    pub step_type: WorkflowStepType,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub goal_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub condition: Option<StepCondition>,
    #[serde(default)]
    pub on_error: StepErrorPolicy,
    #[serde(default)]
    pub fallback_step_id: Option<String>,
    #[serde(default)]
    pub approval_summary: Option<String>,
    #[serde(default)]
    pub risk_tier: Option<String>,
    #[serde(default)]
    pub max_iterations: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDefinition {
    pub steps: Vec<WorkflowStepDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRecord {
    pub id: String,
    pub name: String,
    pub version: i64,
    pub description: Option<String>,
    pub definition_json: Value,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRunRecord {
    pub id: String,
    pub workflow_id: String,
    pub trigger_source: String,
    pub status: String,
    pub step_states_json: Value,
    pub inputs_json: Value,
    pub outputs_json: Value,
    pub error_json: Option<Value>,
    pub pending_approval_id: Option<String>,
    pub correlation_id: String,
    pub started_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWorkflowInput {
    pub name: String,
    pub description: Option<String>,
    pub definition_json: Value,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateWorkflowInput {
    pub description: Option<Option<String>>,
    pub definition_json: Option<Value>,
    pub enabled: Option<bool>,
}

/// Validates and executes DAG Workflow Pipelines (`M6`): parallel branches, sequential
/// step-output passing, conditional branching, `I3` approval gates, and `on_error` recovery.
#[derive(Clone)]
pub struct WorkflowService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    runtime: AgentRuntimeEngine,
    active_cancels: Arc<RwLock<HashMap<String, CancellationToken>>>,
}

impl WorkflowService {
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
            active_cancels: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn create_workflow(
        &self,
        input: CreateWorkflowInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkflowRecord> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CraftoriaError::validation_field(
                "EMPTY_WORKFLOW_NAME",
                "name",
                "workflow name cannot be empty",
                "Workflow name cannot be empty.",
            ));
        }

        let def = self
            .validate_definition_value(&input.definition_json)
            .await?;
        let def_str = serde_json::to_string(&def)
            .map_err(|e| CraftoriaError::Internal(format!("serialize workflow def: {e}")))?;

        let wf_id = format!("wf_{}", new_id());
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO workflows (id, name, version, description, definition_json, enabled, created_at, updated_at)
            VALUES (?, ?, 1, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&wf_id)
        .bind(&name)
        .bind(&input.description)
        .bind(&def_str)
        .bind(if input.enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "WORKFLOW_NAME_CONFLICT",
                format!("workflow '{name}' already exists"),
            ));
        }
        res?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workflow.created".to_string(),
                    target_resource: format!("workflow:{wf_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "name": name,
                        "step_count": def.steps.len(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.get_workflow(&wf_id).await
    }

    pub async fn update_workflow(
        &self,
        wf_id: &str,
        input: UpdateWorkflowInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkflowRecord> {
        let existing = self.get_workflow(wf_id).await?;
        let next_desc = input.description.unwrap_or(existing.description);
        let next_enabled = input.enabled.unwrap_or(existing.enabled);
        let (next_def_str, next_ver) = if let Some(def_val) = input.definition_json {
            let parsed = self.validate_definition_value(&def_val).await?;
            let s = serde_json::to_string(&parsed)
                .map_err(|e| CraftoriaError::Internal(format!("serialize workflow def: {e}")))?;
            (s, existing.version + 1)
        } else {
            (
                serde_json::to_string(&existing.definition_json).unwrap_or_default(),
                existing.version,
            )
        };

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE workflows SET version = ?, description = ?, definition_json = ?, enabled = ?, updated_at = ? WHERE id = ?",
        )
        .bind(next_ver)
        .bind(&next_desc)
        .bind(&next_def_str)
        .bind(if next_enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(wf_id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workflow.updated".to_string(),
                    target_resource: format!("workflow:{wf_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "version": next_ver, "enabled": next_enabled }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.get_workflow(wf_id).await
    }

    pub async fn list_workflows(&self) -> Result<Vec<WorkflowRecord>> {
        let rows = sqlx::query(
            "SELECT id, name, version, description, definition_json, enabled, created_at, updated_at FROM workflows ORDER BY created_at DESC",
        )
        .fetch_all(self.db.read_pool())
        .await?;
        Ok(rows.into_iter().map(row_to_workflow).collect())
    }

    pub async fn get_workflow(&self, id: &str) -> Result<WorkflowRecord> {
        let row = sqlx::query(
            "SELECT id, name, version, description, definition_json, enabled, created_at, updated_at FROM workflows WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found("WORKFLOW_NOT_FOUND", format!("workflow '{id}' not found"))
        })?;
        Ok(row_to_workflow(row))
    }

    pub async fn get_run(&self, run_id: &str) -> Result<WorkflowRunRecord> {
        let row = sqlx::query(
            "SELECT id, workflow_id, trigger_source, status, step_states_json, inputs_json, outputs_json, error_json, pending_approval_id, correlation_id, started_at, completed_at FROM workflow_runs WHERE id = ?",
        )
        .bind(run_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "WORKFLOW_RUN_NOT_FOUND",
                format!("workflow run '{run_id}' not found"),
            )
        })?;
        Ok(row_to_run(row))
    }

    pub async fn list_runs(&self, workflow_id: Option<&str>) -> Result<Vec<WorkflowRunRecord>> {
        let mut qb = sqlx::QueryBuilder::new(
            "SELECT id, workflow_id, trigger_source, status, step_states_json, inputs_json, outputs_json, error_json, pending_approval_id, correlation_id, started_at, completed_at FROM workflow_runs WHERE 1=1",
        );
        if let Some(wid) = workflow_id {
            qb.push(" AND workflow_id = ");
            qb.push_bind(wid);
        }
        qb.push(" ORDER BY started_at DESC LIMIT 100");
        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        Ok(rows.into_iter().map(row_to_run).collect())
    }

    /// Execute a registered workflow asynchronously (`POST /api/v1/workflows/{id}/execute`).
    pub async fn execute_workflow(
        &self,
        workflow_id: &str,
        trigger_source: &str,
        inputs: Value,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkflowRunRecord> {
        let wf = self.get_workflow(workflow_id).await?;
        if !wf.enabled {
            return Err(CraftoriaError::conflict(
                "WORKFLOW_DISABLED",
                format!("workflow '{}' is disabled", wf.name),
            ));
        }

        let def: WorkflowDefinition = serde_json::from_value(wf.definition_json.clone())
            .map_err(|e| CraftoriaError::Internal(format!("corrupt workflow definition: {e}")))?;

        let mut init_states = Map::new();
        for s in &def.steps {
            init_states.insert(
                s.id.clone(),
                serde_json::json!({ "status": "pending", "task_id": Value::Null }),
            );
        }

        let run_id = format!("wfr_{}", new_id());
        let now = now_utc_iso();
        let states_str =
            serde_json::to_string(&Value::Object(init_states)).unwrap_or_else(|_| "{}".into());
        let inputs_str = serde_json::to_string(&inputs).unwrap_or_else(|_| "{}".into());

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO workflow_runs (
                id, workflow_id, trigger_source, status, step_states_json,
                inputs_json, outputs_json, correlation_id, started_at
            ) VALUES (?, ?, ?, 'running', ?, ?, '{}', ?, ?)
            "#,
        )
        .bind(&run_id)
        .bind(workflow_id)
        .bind(trigger_source)
        .bind(&states_str)
        .bind(&inputs_str)
        .bind(correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let evt = EventEnvelope::new(
            "workflow.started",
            "workflow-eng",
            SourceDomain::Agent,
            run_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workflow_run_id": run_id,
                "workflow_id": workflow_id,
                "trigger_source": trigger_source,
                "status": "running",
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workflow.started".to_string(),
                    target_resource: format!("workflow_run:{run_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "workflow_id": workflow_id,
                        "trigger_source": trigger_source,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;
        self.events.publish(evt);

        self.spawn_run_driver(run_id.clone(), def, inputs, correlation_id.to_string())
            .await;

        self.get_run(&run_id).await
    }

    /// Drive an existing `workflow_runs` row created by automation triggers (`F1`/`F4`/`F5`),
    /// preserving any already-created entry step task while continuing full DAG downstream steps!
    pub async fn spawn_existing_run_driver(
        &self,
        run_id: String,
        definition_json: Value,
        inputs: Value,
        entry_task: Option<(String, String)>,
        correlation_id: String,
    ) -> Result<()> {
        let def: WorkflowDefinition = serde_json::from_value(definition_json)
            .map_err(|e| CraftoriaError::validation("INVALID_WORKFLOW_DEF", e.to_string()))?;

        let mut init_states = Map::new();
        for s in &def.steps {
            let st = if let Some((ref step_id, ref tid)) = entry_task
                && &s.id == step_id
            {
                serde_json::json!({ "status": "running_pre_spawned", "task_id": tid })
            } else {
                serde_json::json!({ "status": "pending", "task_id": Value::Null })
            };
            init_states.insert(s.id.clone(), st);
        }

        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE workflow_runs SET step_states_json = ?, inputs_json = ? WHERE id = ?")
            .bind(
                serde_json::to_string(&Value::Object(init_states)).unwrap_or_else(|_| "{}".into()),
            )
            .bind(serde_json::to_string(&inputs).unwrap_or_else(|_| "{}".into()))
            .bind(&run_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        self.spawn_run_driver(run_id, def, inputs, correlation_id)
            .await;
        Ok(())
    }

    /// Cancel all active workflow drivers during graceful shutdown (`F-07`).
    pub async fn shutdown_all(&self) {
        let cancels: Vec<CancellationToken> =
            self.active_cancels.read().await.values().cloned().collect();
        for tok in cancels {
            tok.cancel();
        }
    }

    pub async fn cancel_run(
        &self,
        run_id: &str,
        correlation_id: &str,
    ) -> Result<WorkflowRunRecord> {
        let run = self.get_run(run_id).await?;
        if matches!(run.status.as_str(), "completed" | "failed" | "cancelled") {
            return Ok(run);
        }
        if let Some(tok) = self.active_cancels.read().await.get(run_id).cloned() {
            tok.cancel();
        }
        let task_rows = sqlx::query(
            "SELECT id FROM tasks WHERE workflow_run_id = ? AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED')",
        )
        .bind(run_id)
        .fetch_all(self.db.read_pool())
        .await?;
        for r in task_rows {
            let tid: String = r.get("id");
            let _ = self.runtime.cancel_task(&tid, correlation_id).await;
        }
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE workflow_runs SET status = 'cancelled', completed_at = ?, pending_approval_id = NULL WHERE id = ?")
            .bind(&now)
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
        let evt = EventEnvelope::new(
            "workflow.cancelled",
            "workflow-eng",
            SourceDomain::Agent,
            run_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({ "workflow_run_id": run_id }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);
        self.get_run(run_id).await
    }

    /// Strict acyclic DAG & reference validation (`M6`, `422 WORKFLOW_CYCLE_DETECTED`).
    pub async fn validate_definition_value(&self, val: &Value) -> Result<WorkflowDefinition> {
        let def: WorkflowDefinition = serde_json::from_value(val.clone()).map_err(|e| {
            CraftoriaError::validation_field(
                "INVALID_WORKFLOW_DEFINITION",
                "definition_json",
                format!("invalid workflow definition schema: {e}"),
                "Invalid workflow definition.",
            )
        })?;
        if def.steps.is_empty() {
            return Err(CraftoriaError::validation_field(
                "EMPTY_WORKFLOW_STEPS",
                "definition_json.steps",
                "workflow must define at least one step",
                "Workflow must have at least one step.",
            ));
        }

        let mut ids = HashSet::new();
        let mut by_id = HashMap::new();
        for s in &def.steps {
            let trimmed = s.id.trim();
            if trimmed.is_empty() || trimmed != s.id {
                return Err(CraftoriaError::validation(
                    "INVALID_STEP_ID",
                    "workflow step id must be non-empty and trimmed",
                ));
            }
            if !ids.insert(s.id.clone()) {
                return Err(CraftoriaError::validation(
                    "DUPLICATE_STEP_ID",
                    format!("duplicate step id '{}'", s.id),
                ));
            }
            if s.step_type == WorkflowStepType::AgentTask {
                let agent_id = s.agent_id.as_deref().map(str::trim).unwrap_or("");
                if agent_id.is_empty() {
                    return Err(CraftoriaError::validation(
                        "MISSING_STEP_AGENT",
                        format!("agent_task step '{}' requires agent_id", s.id),
                    ));
                }
                let row: Option<(String,)> = sqlx::query_as("SELECT id FROM agents WHERE id = ?")
                    .bind(agent_id)
                    .fetch_optional(self.db.read_pool())
                    .await?;
                if row.is_none() {
                    return Err(CraftoriaError::validation(
                        "UNKNOWN_WORKFLOW_AGENT",
                        format!("step '{}' references missing agent '{}'", s.id, agent_id),
                    ));
                }
            }
            by_id.insert(s.id.clone(), s);
        }

        // Validate dependency/fallback references and construct adjacency list for Kahn cycle check.
        let mut adj: HashMap<String, Vec<String>> = HashMap::new();
        let mut indegree: HashMap<String, usize> = HashMap::new();
        for s in &def.steps {
            adj.entry(s.id.clone()).or_default();
            indegree.entry(s.id.clone()).or_insert(0);
        }

        for s in &def.steps {
            for dep in &s.depends_on {
                if dep == &s.id {
                    return Err(CraftoriaError::validation(
                        "WORKFLOW_CYCLE_DETECTED",
                        format!("self-dependency cycle detected on step '{}'", s.id),
                    ));
                }
                if !by_id.contains_key(dep) {
                    return Err(CraftoriaError::validation(
                        "UNKNOWN_STEP_DEPENDENCY",
                        format!("step '{}' depends on unknown step '{dep}'", s.id),
                    ));
                }
                adj.entry(dep.clone()).or_default().push(s.id.clone());
                *indegree.entry(s.id.clone()).or_insert(0) += 1;
            }
            if let Some(ref fb) = s.fallback_step_id {
                if fb == &s.id {
                    return Err(CraftoriaError::validation(
                        "WORKFLOW_CYCLE_DETECTED",
                        format!("self-fallback cycle detected on step '{}'", s.id),
                    ));
                }
                if !by_id.contains_key(fb) {
                    return Err(CraftoriaError::validation(
                        "UNKNOWN_FALLBACK_STEP",
                        format!("step '{}' references unknown fallback '{fb}'", s.id),
                    ));
                }
                adj.entry(s.id.clone()).or_default().push(fb.clone());
                *indegree.entry(fb.clone()).or_insert(0) += 1;
            }
            if let Some(ref cond) = s.condition {
                if !by_id.contains_key(&cond.step_id) {
                    return Err(CraftoriaError::validation(
                        "UNKNOWN_CONDITION_STEP",
                        format!(
                            "step '{}' condition references unknown step '{}'",
                            s.id, cond.step_id
                        ),
                    ));
                }
                if !s.depends_on.iter().any(|d| d == &cond.step_id) {
                    return Err(CraftoriaError::validation(
                        "CONDITION_STEP_NOT_IN_DEPENDS_ON",
                        format!(
                            "step '{}' condition references '{}' which must also be listed in depends_on",
                            s.id, cond.step_id
                        ),
                    ));
                }
            }
        }

        // Kahn topological sort (`WORKFLOW_CYCLE_DETECTED` if any cycle remains).
        let mut q: VecDeque<String> = indegree
            .iter()
            .filter(|(_, deg)| **deg == 0)
            .map(|(k, _)| k.clone())
            .collect();
        let mut visited = 0usize;
        while let Some(node) = q.pop_front() {
            visited += 1;
            if let Some(neighbors) = adj.get(&node) {
                for nxt in neighbors {
                    if let Some(deg) = indegree.get_mut(nxt) {
                        *deg -= 1;
                        if *deg == 0 {
                            q.push_back(nxt.clone());
                        }
                    }
                }
            }
        }
        if visited != def.steps.len() {
            return Err(CraftoriaError::validation(
                "WORKFLOW_CYCLE_DETECTED",
                "workflow definition contains a cycle",
            ));
        }

        Ok(def)
    }

    async fn spawn_run_driver(
        &self,
        run_id: String,
        def: WorkflowDefinition,
        inputs: Value,
        correlation_id: String,
    ) {
        let cancel = CancellationToken::new();
        self.active_cancels
            .write()
            .await
            .insert(run_id.clone(), cancel.clone());

        let svc = self.clone();
        tokio::spawn(async move {
            if let Err(err) = svc
                .drive_run(run_id.clone(), def, inputs, correlation_id.clone(), cancel)
                .await
            {
                tracing::warn!(workflow_run_id = %run_id, error = %err, "workflow driver exited with error");
                let err_val = serde_json::json!({ "error": err.client_message() });
                let tx_res = svc.db.begin_write().await;
                if let Ok(mut tx) = tx_res {
                    let _ = sqlx::query(
                        "UPDATE workflow_runs SET status = 'failed', error_json = ?, completed_at = ? WHERE id = ? AND status NOT IN ('completed', 'failed', 'cancelled')",
                    )
                    .bind(serde_json::to_string(&err_val).unwrap_or_else(|_| "{}".into()))
                    .bind(now_utc_iso())
                    .bind(&run_id)
                    .execute(&mut *tx)
                    .await;
                    let _ = tx.commit().await;
                }
            }
            svc.active_cancels.write().await.remove(&run_id);
        });
    }

    async fn drive_run(
        &self,
        run_id: String,
        def: WorkflowDefinition,
        inputs: Value,
        correlation_id: String,
        cancel: CancellationToken,
    ) -> Result<()> {
        let fallback_targets: HashSet<String> = def
            .steps
            .iter()
            .filter_map(|s| s.fallback_step_id.clone())
            .collect();
        let mut activated_fallbacks: HashSet<String> = HashSet::new();

        let existing_run = self.get_run(&run_id).await?;
        let mut step_states: Map<String, Value> = existing_run
            .step_states_json
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut outputs: Map<String, Value> = existing_run
            .outputs_json
            .as_object()
            .cloned()
            .unwrap_or_default();

        // Mark fallback-only steps dormant until explicitly triggered by predecessor failure.
        for fb_id in &fallback_targets {
            if let Some(st) = step_states.get(fb_id)
                && st.get("status").and_then(Value::as_str) == Some("pending")
            {
                step_states.insert(fb_id.clone(), serde_json::json!({ "status": "dormant" }));
            }
        }
        self.persist_run_progress(&run_id, "running", &step_states, &outputs, None, None)
            .await?;

        let mut active_set: JoinSet<(String, std::result::Result<String, String>)> = JoinSet::new();
        let mut running_ids: HashSet<String> = HashSet::new();

        // Re-attach any pre-spawned entry task from F1/F4/F5 triggers seamlessly.
        for step in &def.steps {
            if let Some(st_val) = step_states.get(&step.id)
                && st_val.get("status").and_then(Value::as_str) == Some("running_pre_spawned")
                && let Some(tid) = st_val
                    .get("task_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            {
                step_states.insert(
                    step.id.clone(),
                    serde_json::json!({ "status": "running", "task_id": tid }),
                );
                running_ids.insert(step.id.clone());
                let svc = self.clone();
                let step_id = step.id.clone();
                let cancel_clone = cancel.clone();
                active_set.spawn(async move {
                    let res = match svc
                        .runtime
                        .tasks()
                        .wait_for_terminal(&tid, &cancel_clone)
                        .await
                    {
                        Ok(Some(t)) if t.status == TaskStatus::Completed => {
                            Ok(t.result_summary.unwrap_or_default())
                        }
                        Ok(Some(t)) => {
                            Err(format!("task finished with status {}", t.status.as_str()))
                        }
                        Ok(None) => Err("cancelled".to_string()),
                        Err(e) => Err(e.client_message()),
                    };
                    (step_id, res)
                });
            }
        }

        loop {
            if cancel.is_cancelled() {
                self.finish_run(
                    &run_id,
                    "cancelled",
                    &step_states,
                    &outputs,
                    None,
                    &correlation_id,
                )
                .await?;
                return Ok(());
            }

            // Determine ready steps whose dependencies have settled cleanly.
            let mut ready: Vec<WorkflowStepDefinition> = Vec::new();
            for step in &def.steps {
                let st_status = step_states
                    .get(&step.id)
                    .and_then(|v| v.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("pending");

                let is_ready = match st_status {
                    "pending" => !fallback_targets.contains(&step.id),
                    "dormant" => activated_fallbacks.contains(&step.id),
                    _ => false,
                };
                if !is_ready {
                    continue;
                }

                let deps_settled = step.depends_on.iter().all(|dep_id| {
                    let dst = step_states
                        .get(dep_id)
                        .and_then(|v| v.get("status"))
                        .and_then(Value::as_str)
                        .unwrap_or("pending");
                    matches!(dst, "completed" | "skipped" | "failed_continued")
                });
                if deps_settled {
                    ready.push(step.clone());
                }
            }

            for step in ready {
                // Evaluate optional conditional branch before executing step (`M6`).
                if let Some(ref cond) = step.condition
                    && !evaluate_condition(cond, &outputs)
                {
                    step_states.insert(
                        step.id.clone(),
                        serde_json::json!({ "status": "skipped", "reason": "condition_false" }),
                    );
                    outputs.insert(step.id.clone(), Value::Null);
                    continue;
                }

                match step.step_type {
                    WorkflowStepType::AgentTask => {
                        let agent_id = step.agent_id.clone().unwrap_or_default();
                        let raw_prompt = step
                            .prompt
                            .clone()
                            .or(step.description.clone())
                            .unwrap_or_else(|| format!("Execute workflow step '{}'", step.id));
                        let prompt = interpolate_template(&raw_prompt, &inputs, &outputs);

                        let mut tx = self.db.begin_write().await?;
                        let (task, task_evt) = self
                            .runtime
                            .tasks()
                            .create_task_in_tx(
                                &mut tx,
                                CreateTaskRowInput {
                                    session_id: None,
                                    agent_id,
                                    workspace_id: step.workspace_id.clone(),
                                    goal_id: step.goal_id.clone(),
                                    parent_task_id: None,
                                    correlation_id: correlation_id.clone(),
                                    prompt,
                                    initial_plan: None,
                                },
                                TaskOrigin {
                                    workflow_run_id: Some(run_id.clone()),
                                    ..Default::default()
                                },
                            )
                            .await?;
                        tx.commit().await?;
                        self.events.publish(task_evt);

                        let tid = task.id.clone();
                        step_states.insert(
                            step.id.clone(),
                            serde_json::json!({ "status": "running", "task_id": tid }),
                        );
                        running_ids.insert(step.id.clone());

                        self.runtime
                            .spawn_existing_task(
                                tid.clone(),
                                None,
                                PlanningMode::Auto,
                                Vec::new(),
                                step.max_iterations,
                            )
                            .await;

                        let svc = self.clone();
                        let sid = step.id.clone();
                        let cancel_clone = cancel.clone();
                        active_set.spawn(async move {
                            let res = match svc
                                .runtime
                                .tasks()
                                .wait_for_terminal(&tid, &cancel_clone)
                                .await
                            {
                                Ok(Some(t)) if t.status == TaskStatus::Completed => {
                                    Ok(t.result_summary.unwrap_or_default())
                                }
                                Ok(Some(t)) => {
                                    Err(format!("task finished with status {}", t.status.as_str()))
                                }
                                Ok(None) => Err("cancelled".to_string()),
                                Err(e) => Err(e.client_message()),
                            };
                            (sid, res)
                        });
                    }
                    WorkflowStepType::ApprovalGate => {
                        let summary = step
                            .approval_summary
                            .clone()
                            .unwrap_or_else(|| format!("Approve workflow step '{}'", step.id));
                        let summary = interpolate_template(&summary, &inputs, &outputs);
                        let risk_str = match step.risk_tier.as_deref() {
                            Some("medium") => "medium",
                            _ => "high",
                        };
                        let agent_id = match step.agent_id.clone() {
                            Some(a) => a,
                            None => self.default_agent_id().await?,
                        };

                        let apr_id = self
                            .create_workflow_approval_gate(
                                &run_id,
                                &step.id,
                                &agent_id,
                                &summary,
                                risk_str,
                                &correlation_id,
                            )
                            .await?;

                        step_states.insert(
                            step.id.clone(),
                            serde_json::json!({
                                "status": "awaiting_approval",
                                "approval_id": apr_id,
                            }),
                        );
                        running_ids.insert(step.id.clone());
                        self.persist_run_progress(
                            &run_id,
                            "awaiting_approval",
                            &step_states,
                            &outputs,
                            Some(&apr_id),
                            None,
                        )
                        .await?;

                        let svc = self.clone();
                        let sid = step.id.clone();
                        let r_id = run_id.clone();
                        let corr = correlation_id.clone();
                        let cancel_clone = cancel.clone();
                        active_set.spawn(async move {
                            let decision =
                                svc.wait_for_approval_decision(&apr_id, &cancel_clone).await;
                            let _ = svc.reconcile_gate_task(&r_id, &sid, decision, &corr).await;
                            match decision {
                                ApprovalDecision::Approved => {
                                    (sid, Ok(format!("approved:{apr_id}")))
                                }
                                ApprovalDecision::Denied => {
                                    (sid, Err(format!("workflow approval '{apr_id}' denied")))
                                }
                            }
                        });
                    }
                }
            }

            let active_apr_id: Option<String> = step_states
                .values()
                .find(|v| v.get("status").and_then(Value::as_str) == Some("awaiting_approval"))
                .and_then(|v| v.get("approval_id").and_then(Value::as_str))
                .map(str::to_string);
            self.persist_run_progress(
                &run_id,
                if active_apr_id.is_some() {
                    "awaiting_approval"
                } else {
                    "running"
                },
                &step_states,
                &outputs,
                active_apr_id.as_deref(),
                None,
            )
            .await?;

            if running_ids.is_empty() {
                // No more active or ready steps: mark dormant fallbacks skipped and finish.
                for st in step_states.values_mut() {
                    if st.get("status").and_then(Value::as_str) == Some("dormant") {
                        *st =
                            serde_json::json!({ "status": "skipped", "reason": "fallback_unused" });
                    }
                }
                self.finish_run(
                    &run_id,
                    "completed",
                    &step_states,
                    &outputs,
                    None,
                    &correlation_id,
                )
                .await?;
                return Ok(());
            }

            let Some(joined) = active_set.join_next().await else {
                continue;
            };
            let (finished_id, outcome) = match joined {
                Ok(pair) => pair,
                Err(e) => {
                    self.finish_run(
                        &run_id,
                        "failed",
                        &step_states,
                        &outputs,
                        Some(serde_json::json!({ "error": format!("step join failure: {e}") })),
                        &correlation_id,
                    )
                    .await?;
                    return Ok(());
                }
            };
            running_ids.remove(&finished_id);

            let step_def = def.steps.iter().find(|s| s.id == finished_id).cloned();
            match outcome {
                Ok(text) => {
                    let prev_tid = step_states
                        .get(&finished_id)
                        .and_then(|v| v.get("task_id"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    step_states.insert(
                        finished_id.clone(),
                        serde_json::json!({
                            "status": "completed",
                            "task_id": prev_tid,
                            "output": text,
                        }),
                    );
                    outputs.insert(finished_id.clone(), Value::String(text));
                    self.events.publish(EventEnvelope::new(
                        "workflow.step_completed",
                        "workflow-eng",
                        SourceDomain::Agent,
                        run_id.clone(),
                        correlation_id.clone(),
                        None,
                        serde_json::json!({
                            "workflow_run_id": run_id,
                            "step_id": finished_id,
                        }),
                    ));
                }
                Err(err_msg) => {
                    let policy = step_def
                        .as_ref()
                        .map(|s| s.on_error)
                        .unwrap_or(StepErrorPolicy::Fail);
                    match policy {
                        StepErrorPolicy::Fail => {
                            step_states.insert(
                                finished_id.clone(),
                                serde_json::json!({ "status": "failed", "error": err_msg }),
                            );
                            cancel.cancel();
                            // Cancel any still-running sibling tasks in this workflow run (`F-08`).
                            if let Ok(sibling_ids) = sqlx::query_scalar::<_, String>(
                                "SELECT id FROM tasks WHERE workflow_run_id = ? AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED')",
                            )
                            .bind(&run_id)
                            .fetch_all(self.db.read_pool())
                            .await
                            {
                                for tid in sibling_ids {
                                    let _ = self.runtime.cancel_task(&tid, &correlation_id).await;
                                }
                            }
                            self.finish_run(
                                &run_id,
                                "failed",
                                &step_states,
                                &outputs,
                                Some(serde_json::json!({
                                    "failed_step": finished_id,
                                    "message": err_msg,
                                })),
                                &correlation_id,
                            )
                            .await?;
                            return Ok(());
                        }
                        StepErrorPolicy::Continue => {
                            step_states.insert(
                                finished_id.clone(),
                                serde_json::json!({
                                    "status": "failed_continued",
                                    "error": err_msg,
                                }),
                            );
                            outputs.insert(finished_id.clone(), Value::Null);
                        }
                        StepErrorPolicy::Fallback => {
                            step_states.insert(
                                finished_id.clone(),
                                serde_json::json!({
                                    "status": "failed_continued",
                                    "error": err_msg,
                                }),
                            );
                            outputs.insert(finished_id.clone(), Value::Null);
                            if let Some(fb) = step_def.and_then(|s| s.fallback_step_id) {
                                activated_fallbacks.insert(fb);
                            }
                        }
                    }
                }
            }
        }
    }

    async fn create_workflow_approval_gate(
        &self,
        run_id: &str,
        step_id: &str,
        agent_id: &str,
        summary: &str,
        risk_tier: &str,
        correlation_id: &str,
    ) -> Result<String> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let (gate_task, task_evt) = self
            .runtime
            .tasks()
            .create_task_in_tx(
                &mut tx,
                CreateTaskRowInput {
                    session_id: None,
                    agent_id: agent_id.to_string(),
                    workspace_id: None,
                    goal_id: None,
                    parent_task_id: None,
                    correlation_id: correlation_id.to_string(),
                    prompt: format!("[WORKFLOW APPROVAL GATE][{step_id}] {summary}"),
                    initial_plan: None,
                },
                TaskOrigin {
                    workflow_run_id: Some(run_id.to_string()),
                    ..Default::default()
                },
            )
            .await?;

        sqlx::query("UPDATE tasks SET status = 'AWAITING_APPROVAL', updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&gate_task.id)
            .execute(&mut *tx)
            .await?;

        let apr_id = format!("apr_{}", new_id());
        let payload = serde_json::json!({
            "workflow_run_id": run_id,
            "step_id": step_id,
            "approval_gate": true,
            "action_hash": ApprovalService::compute_action_hash(
                "tool_call",
                &format!("workflow:{run_id}:{step_id}"),
                &serde_json::json!({ "summary": summary }),
            ),
        });
        sqlx::query(
            r#"
            INSERT INTO approvals (
                id, task_id, tool_execution_id, action_type, risk_tier, summary,
                payload_redacted_json, status, created_at
            ) VALUES (?, ?, NULL, 'tool_call', ?, ?, ?, 'pending', ?)
            "#,
        )
        .bind(&apr_id)
        .bind(&gate_task.id)
        .bind(if risk_tier == "medium" {
            "medium"
        } else {
            "high"
        })
        .bind(summary)
        .bind(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()))
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at) VALUES (?, 'approval', 'warning', ?, ?, ?, ?)",
        )
        .bind(format!("ntf_{}", new_id()))
        .bind(format!("Workflow approval required: {step_id}"))
        .bind(summary)
        .bind(&apr_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let wf_evt = EventEnvelope::new(
            "workflow.approval_requested",
            "workflow-eng",
            SourceDomain::Security,
            apr_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workflow_run_id": run_id,
                "step_id": step_id,
                "approval_id": apr_id,
                "risk_tier": RiskTier::High.as_str(),
            }),
        );
        insert_outbox_event(&mut tx, &wf_evt).await?;
        tx.commit().await?;

        self.events.publish(task_evt);
        self.events.publish(wf_evt);
        Ok(apr_id)
    }

    async fn wait_for_approval_decision(
        &self,
        approval_id: &str,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        let mut rx = self.events.subscribe();
        loop {
            if let Ok(Some((st,))) =
                sqlx::query_as::<_, (String,)>("SELECT status FROM approvals WHERE id = ?")
                    .bind(approval_id)
                    .fetch_optional(self.db.read_pool())
                    .await
            {
                if st == "approved" {
                    return ApprovalDecision::Approved;
                }
                if st == "denied" || st == "cancelled" {
                    return ApprovalDecision::Denied;
                }
            }
            if cancel.is_cancelled() {
                return ApprovalDecision::Denied;
            }
            tokio::select! {
                _ = cancel.cancelled() => return ApprovalDecision::Denied,
                ev = rx.recv() => {
                    // Only wake DB check immediately for relevant approval events (`F-31`).
                    if let Ok(env) = ev
                        && env.aggregate_id != approval_id
                        && !env.event_type.starts_with("approval.")
                    {
                        continue;
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
        }
    }

    async fn reconcile_gate_task(
        &self,
        run_id: &str,
        step_id: &str,
        decision: ApprovalDecision,
        correlation_id: &str,
    ) -> Result<()> {
        let step_prefix = format!("[WORKFLOW APPROVAL GATE][{step_id}]%");
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT id, status FROM tasks WHERE workflow_run_id = ? AND prompt_redacted LIKE ? AND status IN ('AWAITING_APPROVAL', 'RUNNING') ORDER BY created_at DESC LIMIT 1",
        )
        .bind(run_id)
        .bind(&step_prefix)
        .fetch_optional(self.db.read_pool())
        .await?;
        if let Some((tid, _)) = row {
            match decision {
                ApprovalDecision::Approved => {
                    let _ = self
                        .runtime
                        .tasks()
                        .transition_status(
                            &tid,
                            TaskStatus::Completed,
                            "task.completed",
                            serde_json::json!({ "workflow_step": step_id, "approved": true }),
                            correlation_id,
                            Some("approved"),
                            None,
                            None,
                        )
                        .await;
                }
                ApprovalDecision::Denied => {
                    let err_val = serde_json::json!({ "code": "APPROVAL_DENIED" });
                    let _ = self
                        .runtime
                        .tasks()
                        .transition_status(
                            &tid,
                            TaskStatus::Failed,
                            "task.failed",
                            serde_json::json!({ "workflow_step": step_id, "approved": false }),
                            correlation_id,
                            Some("denied"),
                            None,
                            Some(&err_val),
                        )
                        .await;
                }
            }
        }
        Ok(())
    }

    async fn default_agent_id(&self) -> Result<String> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM agents WHERE enabled = 1 ORDER BY created_at ASC LIMIT 1",
        )
        .fetch_optional(self.db.read_pool())
        .await?;
        row.map(|(id,)| id).ok_or_else(|| {
            CraftoriaError::validation(
                "NO_AGENTS",
                "no registered agents available for workflow gate",
            )
        })
    }

    async fn persist_run_progress(
        &self,
        run_id: &str,
        status: &str,
        step_states: &Map<String, Value>,
        outputs: &Map<String, Value>,
        pending_approval_id: Option<&str>,
        error_json: Option<Value>,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE workflow_runs
            SET status = ?, step_states_json = ?, outputs_json = ?,
                pending_approval_id = ?, error_json = COALESCE(?, error_json)
            WHERE id = ? AND status NOT IN ('completed', 'failed', 'cancelled')
            "#,
        )
        .bind(status)
        .bind(serde_json::to_string(step_states).unwrap_or_else(|_| "{}".into()))
        .bind(serde_json::to_string(outputs).unwrap_or_else(|_| "{}".into()))
        .bind(pending_approval_id)
        .bind(
            error_json
                .as_ref()
                .and_then(|v| serde_json::to_string(v).ok()),
        )
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn finish_run(
        &self,
        run_id: &str,
        status: &str,
        step_states: &Map<String, Value>,
        outputs: &Map<String, Value>,
        error_json: Option<Value>,
        correlation_id: &str,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            UPDATE workflow_runs
            SET status = ?, step_states_json = ?, outputs_json = ?,
                error_json = COALESCE(?, error_json), pending_approval_id = NULL, completed_at = ?
            WHERE id = ? AND status NOT IN ('completed', 'failed', 'cancelled')
            "#,
        )
        .bind(status)
        .bind(serde_json::to_string(step_states).unwrap_or_else(|_| "{}".into()))
        .bind(serde_json::to_string(outputs).unwrap_or_else(|_| "{}".into()))
        .bind(
            error_json
                .as_ref()
                .and_then(|v| serde_json::to_string(v).ok()),
        )
        .bind(&now)
        .bind(run_id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            tx.commit().await?;
            return Ok(());
        }

        let evt_type = match status {
            "completed" => "workflow.completed",
            "cancelled" => "workflow.cancelled",
            _ => "workflow.failed",
        };
        let evt = EventEnvelope::new(
            evt_type,
            "workflow-eng",
            SourceDomain::Agent,
            run_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workflow_run_id": run_id,
                "status": status,
                "outputs": Value::Object(outputs.clone()),
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);
        Ok(())
    }
}

fn interpolate_template(template: &str, inputs: &Value, outputs: &Map<String, Value>) -> String {
    let mut rendered = template.to_string();
    if let Some(obj) = inputs.as_object() {
        for (k, v) in obj {
            let placeholder = format!("{{{{inputs.{k}}}}}");
            let rep = value_to_inline_str(v);
            rendered = rendered.replace(&placeholder, &rep);
        }
    }
    for (step_id, v) in outputs {
        let placeholder = format!("{{{{steps.{step_id}.output}}}}");
        let rep = value_to_inline_str(v);
        rendered = rendered.replace(&placeholder, &rep);
    }
    rendered
}

fn value_to_inline_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn evaluate_condition(cond: &StepCondition, outputs: &Map<String, Value>) -> bool {
    let val = outputs.get(&cond.step_id).unwrap_or(&Value::Null);
    if let Some(ref expected) = cond.equals {
        return val == expected;
    }
    if let Some(ref needle) = cond.contains {
        return value_to_inline_str(val).contains(needle.as_str());
    }
    if let Some(want_non_empty) = cond.not_empty {
        let is_non_empty = !value_to_inline_str(val).trim().is_empty();
        return is_non_empty == want_non_empty;
    }
    !val.is_null()
}

fn row_to_workflow(r: sqlx::sqlite::SqliteRow) -> WorkflowRecord {
    let def_raw: String = r.get("definition_json");
    WorkflowRecord {
        id: r.get("id"),
        name: r.get("name"),
        version: r.get("version"),
        description: r.get("description"),
        definition_json: serde_json::from_str(&def_raw).unwrap_or(Value::Null),
        enabled: r.get::<i64, _>("enabled") != 0,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_run(r: sqlx::sqlite::SqliteRow) -> WorkflowRunRecord {
    let step_raw: String = r.get("step_states_json");
    let inp_raw: String = r.get("inputs_json");
    let out_raw: String = r.get("outputs_json");
    let err_raw: Option<String> = r.get("error_json");
    WorkflowRunRecord {
        id: r.get("id"),
        workflow_id: r.get("workflow_id"),
        trigger_source: r.get("trigger_source"),
        status: r.get("status"),
        step_states_json: serde_json::from_str(&step_raw).unwrap_or(Value::Null),
        inputs_json: serde_json::from_str(&inp_raw).unwrap_or(Value::Null),
        outputs_json: serde_json::from_str(&out_raw).unwrap_or(Value::Null),
        error_json: err_raw.and_then(|s| serde_json::from_str(&s).ok()),
        pending_approval_id: r.get("pending_approval_id"),
        correlation_id: r.get("correlation_id"),
        started_at: r.get("started_at"),
        completed_at: r.get("completed_at"),
    }
}
