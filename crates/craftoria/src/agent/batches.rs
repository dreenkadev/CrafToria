use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use tokio::sync::{RwLock, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::agent::runtime::task_repo::CreateTaskRowInput;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode, TaskOrigin};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::observability::{BudgetCheckOutcome, ComputeBudgetChecker};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::storage::{Database, insert_outbox_event};

const DEFAULT_BATCH_CONCURRENCY: usize = 4;
const MAX_BATCH_CONCURRENCY: usize = 16;
const MAX_BATCH_ITEMS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchStatus {
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl BatchStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "running" => Some(Self::Running),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum BatchItemInput {
    Prompt(String),
    Structured {
        prompt: String,
        #[serde(default)]
        workspace_id: Option<String>,
        #[serde(default)]
        goal_id: Option<String>,
    },
}

impl BatchItemInput {
    fn into_parts(self) -> (String, Option<String>, Option<String>) {
        match self {
            Self::Prompt(p) => (p, None, None),
            Self::Structured {
                prompt,
                workspace_id,
                goal_id,
            } => (prompt, workspace_id, goal_id),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateBatchInput {
    pub name: Option<String>,
    pub agent_id: String,
    pub workspace_id: Option<String>,
    pub items: Vec<BatchItemInput>,
    #[serde(default)]
    pub fail_fast: bool,
    #[serde(default)]
    pub concurrency_limit: Option<usize>,
    #[serde(default)]
    pub max_retries: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchItemSummary {
    pub task_id: String,
    pub status: String,
    pub prompt_redacted: String,
    pub result_summary: Option<String>,
    pub error_json: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchRecord {
    pub id: String,
    pub name: Option<String>,
    pub agent_id: Option<String>,
    pub workspace_id: Option<String>,
    pub total_items: usize,
    pub succeeded_items: usize,
    pub failed_items: usize,
    pub pending_items: usize,
    pub fail_fast: bool,
    pub concurrency_limit: usize,
    pub max_retries: u32,
    pub paused_reason: Option<String>,
    pub status: BatchStatus,
    pub created_at: String,
    pub completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<BatchItemSummary>>,
}

#[derive(Debug, Clone, Default)]
pub struct ListBatchesFilter {
    pub status: Option<BatchStatus>,
    pub limit: Option<i64>,
}

/// Manages bounded parallel batch task execution (`M5`) with independent failure isolation,
/// `fail_fast` abort, per-item `F8` retries, and `W42` Compute Budget mid-batch pause/resume.
#[derive(Clone)]
pub struct BatchService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    runtime: AgentRuntimeEngine,
    budget_checker: ComputeBudgetChecker,
    active_cancels: Arc<RwLock<HashMap<String, CancellationToken>>>,
}

impl BatchService {
    pub fn new(
        db: Database,
        events: EventBus,
        audit: AuditLogger,
        runtime: AgentRuntimeEngine,
        budget_checker: ComputeBudgetChecker,
    ) -> Self {
        Self {
            db,
            events,
            audit,
            runtime,
            budget_checker,
            active_cancels: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn create_and_start_batch(
        &self,
        input: CreateBatchInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<BatchRecord> {
        if input.items.is_empty() {
            return Err(CraftoriaError::validation_field(
                "EMPTY_BATCH_ITEMS",
                "items",
                "batch items array cannot be empty",
                "Batch must contain at least one item.",
            ));
        }
        if input.items.len() > MAX_BATCH_ITEMS {
            return Err(CraftoriaError::validation_field(
                "BATCH_ITEM_LIMIT_EXCEEDED",
                "items",
                format!("batch item count exceeds maximum limit ({MAX_BATCH_ITEMS})"),
                "Batch item count exceeds configured limit.",
            ));
        }

        // Verify referenced agent & optional workspace exist.
        let agent_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM agents WHERE id = ?")
            .bind(&input.agent_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if agent_exists.is_none() {
            return Err(CraftoriaError::not_found(
                "AGENT_NOT_FOUND",
                format!("agent '{}' not found", input.agent_id),
            ));
        }
        if let Some(ref ws_id) = input.workspace_id {
            let ws_exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM workspaces WHERE id = ?")
                    .bind(ws_id)
                    .fetch_optional(self.db.read_pool())
                    .await?;
            if ws_exists.is_none() {
                return Err(CraftoriaError::not_found(
                    "WORKSPACE_NOT_FOUND",
                    format!("workspace '{ws_id}' not found"),
                ));
            }
        }

        let concurrency_limit = input
            .concurrency_limit
            .unwrap_or(DEFAULT_BATCH_CONCURRENCY)
            .clamp(1, MAX_BATCH_CONCURRENCY);
        let max_retries = input.max_retries.unwrap_or(1).min(5);
        let batch_id = format!("bat_{}", new_id());
        let now = now_utc_iso();
        let total_items = input.items.len();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO batches (
                id, name, agent_id, workspace_id, total_items, succeeded_items, failed_items,
                fail_fast, concurrency_limit, max_retries, status, created_at
            ) VALUES (?, ?, ?, ?, ?, 0, 0, ?, ?, ?, 'running', ?)
            "#,
        )
        .bind(&batch_id)
        .bind(&input.name)
        .bind(&input.agent_id)
        .bind(&input.workspace_id)
        .bind(total_items as i64)
        .bind(if input.fail_fast { 1i64 } else { 0i64 })
        .bind(concurrency_limit as i64)
        .bind(max_retries as i64)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let mut events_to_publish = Vec::with_capacity(total_items + 1);
        let mut item_task_ids = Vec::with_capacity(total_items);

        for raw_item in input.items {
            let (prompt, item_ws, item_goal) = raw_item.into_parts();
            if prompt.trim().is_empty() {
                return Err(CraftoriaError::validation_field(
                    "EMPTY_BATCH_ITEM",
                    "items",
                    "batch item prompt cannot be empty",
                    "Batch item prompt cannot be empty.",
                ));
            }
            let (task, task_evt) = self
                .runtime
                .tasks()
                .create_task_in_tx(
                    &mut tx,
                    CreateTaskRowInput {
                        session_id: None,
                        agent_id: input.agent_id.clone(),
                        workspace_id: item_ws.or_else(|| input.workspace_id.clone()),
                        goal_id: item_goal,
                        parent_task_id: None,
                        correlation_id: correlation_id.to_string(),
                        prompt,
                        initial_plan: None,
                    },
                    TaskOrigin {
                        batch_id: Some(batch_id.clone()),
                        ..Default::default()
                    },
                )
                .await?;
            item_task_ids.push(task.id);
            events_to_publish.push(task_evt);
        }

        let batch_evt = EventEnvelope::new(
            "batch.started",
            "batch-svc",
            SourceDomain::Agent,
            batch_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "batch_id": batch_id,
                "total_items": total_items,
                "fail_fast": input.fail_fast,
                "concurrency_limit": concurrency_limit,
            }),
        );
        insert_outbox_event(&mut tx, &batch_evt).await?;
        events_to_publish.push(batch_evt);

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "batch.created".to_string(),
                    target_resource: format!("batch:{batch_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "total_items": total_items,
                        "fail_fast": input.fail_fast,
                        "concurrency_limit": concurrency_limit,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        tx.commit().await?;
        for evt in events_to_publish {
            self.events.publish(evt);
        }

        self.spawn_batch_driver(batch_id.clone(), item_task_ids, correlation_id.to_string())
            .await;

        self.get_batch(&batch_id, false).await
    }

    pub async fn list_batches(&self, filter: &ListBatchesFilter) -> Result<Vec<BatchRecord>> {
        let mut qb = sqlx::QueryBuilder::new(
            "SELECT id, name, agent_id, workspace_id, total_items, succeeded_items, failed_items, fail_fast, concurrency_limit, max_retries, paused_reason, status, created_at, completed_at FROM batches WHERE 1=1",
        );
        if let Some(status) = filter.status {
            qb.push(" AND status = ");
            qb.push_bind(status.as_str());
        }
        qb.push(" ORDER BY created_at DESC LIMIT ");
        qb.push_bind(filter.limit.unwrap_or(100).clamp(1, 500));

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;
        Ok(rows.into_iter().map(|r| row_to_batch(r, None)).collect())
    }

    pub async fn get_batch(&self, batch_id: &str, include_items: bool) -> Result<BatchRecord> {
        let row = sqlx::query(
            "SELECT id, name, agent_id, workspace_id, total_items, succeeded_items, failed_items, fail_fast, concurrency_limit, max_retries, paused_reason, status, created_at, completed_at FROM batches WHERE id = ?",
        )
        .bind(batch_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found("BATCH_NOT_FOUND", format!("batch '{batch_id}' not found"))
        })?;

        let items = if include_items {
            let item_rows = sqlx::query(
                "SELECT id, status, prompt_redacted, result_summary, error_json FROM tasks WHERE batch_id = ? ORDER BY created_at ASC, id ASC",
            )
            .bind(batch_id)
            .fetch_all(self.db.read_pool())
            .await?;
            Some(
                item_rows
                    .into_iter()
                    .map(|ir| {
                        let err_str: Option<String> = ir.get("error_json");
                        BatchItemSummary {
                            task_id: ir.get("id"),
                            status: ir.get("status"),
                            prompt_redacted: ir.get("prompt_redacted"),
                            result_summary: ir.get("result_summary"),
                            error_json: err_str.and_then(|s| serde_json::from_str(&s).ok()),
                        }
                    })
                    .collect(),
            )
        } else {
            None
        };

        Ok(row_to_batch(row, items))
    }

    pub async fn resume_batch(&self, batch_id: &str, correlation_id: &str) -> Result<BatchRecord> {
        let batch = self.get_batch(batch_id, false).await?;
        if batch.status != BatchStatus::Paused {
            return Err(CraftoriaError::conflict(
                "BATCH_NOT_PAUSED",
                format!(
                    "batch '{batch_id}' is '{}', not paused",
                    batch.status.as_str()
                ),
            ));
        }

        // Verify W42 budget allows resuming before changing state.
        if let BudgetCheckOutcome::Exceeded { reason, .. } = self
            .budget_checker
            .check(
                "",
                batch.agent_id.as_deref().unwrap_or(""),
                batch.workspace_id.as_deref(),
            )
            .await?
        {
            return Err(CraftoriaError::conflict("BUDGET_EXCEEDED", reason));
        }

        let pending_rows = sqlx::query(
            "SELECT id, status FROM tasks WHERE batch_id = ? AND status IN ('CREATED', 'PAUSED') ORDER BY created_at ASC, id ASC",
        )
        .bind(batch_id)
        .fetch_all(self.db.read_pool())
        .await?;
        let pending_ids: Vec<String> = pending_rows.iter().map(|r| r.get("id")).collect();

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "UPDATE batches SET status = 'running', paused_reason = NULL WHERE id = ? AND status = 'paused'",
        )
        .bind(batch_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if res.rows_affected() == 0 {
            return Err(CraftoriaError::conflict(
                "BATCH_NOT_PAUSED",
                format!("batch '{batch_id}' is no longer paused"),
            ));
        }

        if pending_ids.is_empty() {
            self.reconcile_batch_counts(batch_id, correlation_id)
                .await?;
        } else {
            self.spawn_batch_driver(
                batch_id.to_string(),
                pending_ids,
                correlation_id.to_string(),
            )
            .await;
        }
        self.get_batch(batch_id, false).await
    }

    pub async fn cancel_batch(&self, batch_id: &str, correlation_id: &str) -> Result<BatchRecord> {
        let batch = self.get_batch(batch_id, false).await?;
        if matches!(
            batch.status,
            BatchStatus::Completed | BatchStatus::Failed | BatchStatus::Cancelled
        ) {
            return Ok(batch);
        }

        if let Some(tok) = self.active_cancels.read().await.get(batch_id).cloned() {
            tok.cancel();
        }

        let task_rows = sqlx::query(
            "SELECT id, status FROM tasks WHERE batch_id = ? AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED')",
        )
        .bind(batch_id)
        .fetch_all(self.db.read_pool())
        .await?;
        for r in task_rows {
            let tid: String = r.get("id");
            let _ = self.runtime.cancel_task(&tid, correlation_id).await;
        }

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE batches SET status = 'cancelled', completed_at = ? WHERE id = ?")
            .bind(&now)
            .bind(batch_id)
            .execute(&mut *tx)
            .await?;
        let evt = EventEnvelope::new(
            "batch.cancelled",
            "batch-svc",
            SourceDomain::Agent,
            batch_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({ "batch_id": batch_id }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);

        self.reconcile_batch_counts(batch_id, correlation_id)
            .await?;
        self.get_batch(batch_id, false).await
    }

    /// Cancel all active batch drivers during graceful shutdown (`F-07`).
    pub async fn shutdown_all(&self) {
        let cancels: Vec<CancellationToken> =
            self.active_cancels.read().await.values().cloned().collect();
        for tok in cancels {
            tok.cancel();
        }
    }

    async fn spawn_batch_driver(
        &self,
        batch_id: String,
        item_task_ids: Vec<String>,
        correlation_id: String,
    ) {
        let cancel = CancellationToken::new();
        self.active_cancels
            .write()
            .await
            .insert(batch_id.clone(), cancel.clone());

        let svc = self.clone();
        tokio::spawn(async move {
            if let Err(err) = svc
                .drive_batch(batch_id.clone(), item_task_ids, correlation_id, cancel)
                .await
            {
                tracing::error!(batch_id = %batch_id, error = %err, "batch driver terminated with error");
                if let Ok(mut tx) = svc.db.begin_write().await {
                    let _ = sqlx::query(
                        "UPDATE batches SET status = 'failed', paused_reason = ?, completed_at = COALESCE(completed_at, ?) WHERE id = ? AND status = 'running'",
                    )
                    .bind(format!("driver error: {}", err.client_message()))
                    .bind(now_utc_iso())
                    .bind(&batch_id)
                    .execute(&mut *tx)
                    .await;
                    let _ = tx.commit().await;
                }
            }
            svc.active_cancels.write().await.remove(&batch_id);
        });
    }

    async fn drive_batch(
        &self,
        batch_id: String,
        item_task_ids: Vec<String>,
        correlation_id: String,
        batch_cancel: CancellationToken,
    ) -> Result<()> {
        let batch = self.get_batch(&batch_id, false).await?;
        let sem = Arc::new(Semaphore::new(batch.concurrency_limit));
        let budget_paused = Arc::new(AtomicBool::new(false));
        let fail_fast_aborted = Arc::new(AtomicBool::new(false));
        let mut join_set = JoinSet::new();

        for task_id in item_task_ids {
            let Ok(permit) = sem.clone().acquire_owned().await else {
                break;
            };
            if batch_cancel.is_cancelled()
                || budget_paused.load(Ordering::SeqCst)
                || fail_fast_aborted.load(Ordering::SeqCst)
            {
                drop(permit);
                break;
            }

            // W42 Compute Budget pre-check before dispatching each item (`FR-M5-003`).
            if let BudgetCheckOutcome::Exceeded {
                budget_id, reason, ..
            } = self
                .budget_checker
                .check(
                    &task_id,
                    batch.agent_id.as_deref().unwrap_or(""),
                    batch.workspace_id.as_deref(),
                )
                .await?
            {
                drop(permit);
                if !budget_paused.swap(true, Ordering::SeqCst) {
                    self.pause_for_budget(&batch_id, &budget_id, &reason, &correlation_id)
                        .await;
                }
                break;
            }

            let svc = self.clone();
            let b_id = batch_id.clone();
            let corr = correlation_id.clone();
            let fail_fast = batch.fail_fast;
            let max_retries = batch.max_retries;
            let cancel_clone = batch_cancel.clone();
            let paused_flag = budget_paused.clone();
            let aborted_flag = fail_fast_aborted.clone();
            let agent_id_opt = batch.agent_id.clone();
            let ws_id_opt = batch.workspace_id.clone();

            join_set.spawn(async move {
                let _permit = permit;
                if cancel_clone.is_cancelled() || paused_flag.load(Ordering::SeqCst) {
                    return;
                }

                // Dispatch either paused resume or fresh CREATED task execution.
                let cur_status = svc
                    .runtime
                    .tasks()
                    .get_task(&task_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|t| t.status);
                match cur_status {
                    Some(TaskStatus::Paused) => {
                        let _ = svc.runtime.resume_task(&task_id, &corr).await;
                    }
                    Some(TaskStatus::Created) => {
                        svc.runtime
                            .spawn_existing_task(
                                task_id.clone(),
                                None,
                                PlanningMode::Auto,
                                Vec::new(),
                                None,
                            )
                            .await;
                    }
                    _ => {}
                }

                let mut retries_used = 0u32;
                let final_status = loop {
                    let Some(term) = svc
                        .runtime
                        .tasks()
                        .wait_for_terminal(&task_id, &cancel_clone)
                        .await
                        .ok()
                        .flatten()
                    else {
                        break TaskStatus::Cancelled;
                    };
                    if term.status == TaskStatus::Failed
                        && retries_used < max_retries
                        && !cancel_clone.is_cancelled()
                        && !paused_flag.load(Ordering::SeqCst)
                    {
                        if let Ok(BudgetCheckOutcome::Exceeded {
                            budget_id, reason, ..
                        }) = svc
                            .budget_checker
                            .check(
                                &task_id,
                                agent_id_opt.as_deref().unwrap_or(""),
                                ws_id_opt.as_deref(),
                            )
                            .await
                        {
                            if !paused_flag.swap(true, Ordering::SeqCst) {
                                svc.pause_for_budget(&b_id, &budget_id, &reason, &corr)
                                    .await;
                            }
                            break TaskStatus::Failed;
                        }
                        retries_used += 1;
                        if svc.runtime.retry_task(&task_id, &corr).await.is_ok() {
                            continue;
                        }
                    }
                    break term.status;
                };

                let _ = svc.reconcile_batch_counts(&b_id, &corr).await;

                if final_status == TaskStatus::Failed
                    && fail_fast
                    && !aborted_flag.swap(true, Ordering::SeqCst)
                {
                    cancel_clone.cancel();
                }
            });
        }

        while join_set.join_next().await.is_some() {}

        if fail_fast_aborted.load(Ordering::SeqCst) {
            // Cancel any remaining non-terminal items on fail_fast abort.
            let rem = sqlx::query(
                "SELECT id FROM tasks WHERE batch_id = ? AND status NOT IN ('COMPLETED', 'FAILED', 'CANCELLED')",
            )
            .bind(&batch_id)
            .fetch_all(self.db.read_pool())
            .await?;
            for r in rem {
                let tid: String = r.get("id");
                let _ = self.runtime.cancel_task(&tid, &correlation_id).await;
            }
            self.finalize_batch(&batch_id, BatchStatus::Failed, &correlation_id)
                .await?;
            return Ok(());
        }

        if budget_paused.load(Ordering::SeqCst) {
            self.reconcile_batch_counts(&batch_id, &correlation_id)
                .await?;
            return Ok(());
        }

        let current = self.get_batch(&batch_id, false).await?;
        if current.status == BatchStatus::Cancelled {
            self.reconcile_batch_counts(&batch_id, &correlation_id)
                .await?;
            return Ok(());
        }

        let counts = self
            .reconcile_batch_counts(&batch_id, &correlation_id)
            .await?;
        let terminal_status = if current.fail_fast && counts.1 > 0 {
            BatchStatus::Failed
        } else if counts.0 == 0 && counts.1 > 0 {
            BatchStatus::Failed
        } else {
            BatchStatus::Completed
        };
        self.finalize_batch(&batch_id, terminal_status, &correlation_id)
            .await?;
        Ok(())
    }

    async fn pause_for_budget(
        &self,
        batch_id: &str,
        budget_id: &str,
        reason: &str,
        correlation_id: &str,
    ) {
        let now = now_utc_iso();
        if let Ok(mut tx) = self.db.begin_write().await {
            let _ = sqlx::query(
                "UPDATE batches SET status = 'paused', paused_reason = ? WHERE id = ? AND status = 'running'",
            )
            .bind(reason)
            .bind(batch_id)
            .execute(&mut *tx)
            .await;

            let _ = sqlx::query(
                "INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at) VALUES (?, 'budget', 'warning', ?, ?, ?, ?)",
            )
            .bind(format!("ntf_{}", new_id()))
            .bind("Batch paused: compute budget exceeded")
            .bind(reason)
            .bind(batch_id)
            .bind(&now)
            .execute(&mut *tx)
            .await;

            let evt = EventEnvelope::new(
                "batch.paused",
                "batch-svc",
                SourceDomain::Agent,
                batch_id.to_string(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "batch_id": batch_id,
                    "budget_id": budget_id,
                    "reason": reason,
                }),
            );
            let _ = insert_outbox_event(&mut tx, &evt).await;
            if tx.commit().await.is_ok() {
                self.events.publish(evt);
            }
        }
    }

    async fn reconcile_batch_counts(
        &self,
        batch_id: &str,
        _correlation_id: &str,
    ) -> Result<(usize, usize)> {
        let rows = sqlx::query(
            "SELECT status, COUNT(*) as cnt FROM tasks WHERE batch_id = ? GROUP BY status",
        )
        .bind(batch_id)
        .fetch_all(self.db.read_pool())
        .await?;
        let mut succeeded = 0i64;
        let mut failed = 0i64;
        for r in rows {
            let st: String = r.get("status");
            let cnt: i64 = r.get("cnt");
            if st == TaskStatus::Completed.as_str() {
                succeeded += cnt;
            } else if st == TaskStatus::Failed.as_str() || st == TaskStatus::Cancelled.as_str() {
                failed += cnt;
            }
        }
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE batches SET succeeded_items = ?, failed_items = ? WHERE id = ?")
            .bind(succeeded)
            .bind(failed)
            .bind(batch_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((succeeded as usize, failed as usize))
    }

    async fn finalize_batch(
        &self,
        batch_id: &str,
        status: BatchStatus,
        correlation_id: &str,
    ) -> Result<()> {
        let counts = self
            .reconcile_batch_counts(batch_id, correlation_id)
            .await?;
        let now = now_utc_iso();
        let evt_type = if status == BatchStatus::Failed {
            "batch.failed"
        } else {
            "batch.completed"
        };
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE batches SET status = ?, completed_at = ? WHERE id = ? AND status != 'cancelled'")
            .bind(status.as_str())
            .bind(&now)
            .bind(batch_id)
            .execute(&mut *tx)
            .await?;
        let evt = EventEnvelope::new(
            evt_type,
            "batch-svc",
            SourceDomain::Agent,
            batch_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "batch_id": batch_id,
                "status": status.as_str(),
                "succeeded_items": counts.0,
                "failed_items": counts.1,
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);
        Ok(())
    }
}

fn row_to_batch(r: sqlx::sqlite::SqliteRow, items: Option<Vec<BatchItemSummary>>) -> BatchRecord {
    let total = r.get::<i64, _>("total_items").max(0) as usize;
    let succeeded = r.get::<i64, _>("succeeded_items").max(0) as usize;
    let failed = r.get::<i64, _>("failed_items").max(0) as usize;
    let pending = total.saturating_sub(succeeded + failed);
    let status_str: String = r.get("status");
    BatchRecord {
        id: r.get("id"),
        name: r.get("name"),
        agent_id: r.get("agent_id"),
        workspace_id: r.get("workspace_id"),
        total_items: total,
        succeeded_items: succeeded,
        failed_items: failed,
        pending_items: pending,
        fail_fast: r.get::<i64, _>("fail_fast") != 0,
        concurrency_limit: r.get::<i64, _>("concurrency_limit").max(1) as usize,
        max_retries: r.get::<i64, _>("max_retries").max(0) as u32,
        paused_reason: r.get("paused_reason"),
        status: BatchStatus::parse(&status_str).unwrap_or(BatchStatus::Running),
        created_at: r.get("created_at"),
        completed_at: r.get("completed_at"),
        items,
    }
}
