use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::agent::context::tokens::truncate_text_to_tokens;
use crate::agent::runtime::steering::SteeringSignal;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{SourceDomain, SubagentRunStatus};
use crate::events::EventEnvelope;
use crate::observability::{
    BudgetCheckOutcome, ComputeBudgetChecker, TaskUsageRollup, UsageTracker,
};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::permissions::{
    intersect_profiles, is_profile_broader, risk_policy_permissiveness_rank,
};
use crate::security::prompt_guard::{contains_suspicious_override, wrap_untrusted_content};
use crate::storage::insert_outbox_event;
use crate::tools::executor::path_matches_scope_entry;

const MAX_AGENT_MESSAGES_PER_RUN: i64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartialFailurePolicy {
    #[default]
    CompleteWithWarnings,
    FailParentOnAnyFailure,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DelegateSubagentInput {
    pub parent_task_id: String,
    pub role_id: String,
    pub brief: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: Option<String>,
    pub explicit_model_id: Option<String>,
    pub max_iterations: Option<u32>,
    pub correlation_id: String,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub file_scope: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnedSubagent {
    pub subagent_run_id: String,
    pub child_task_id: String,
    pub parent_task_id: String,
    pub parent_agent_id: String,
    pub child_agent_id: String,
    pub child_session_id: String,
    pub role_id: String,
    pub permission_profile_id: String,
    pub workspace_id: Option<String>,
    pub root_correlation_id: String,
    pub depth: u32,
    pub status: SubagentRunStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentRunRecord {
    pub id: String,
    pub parent_task_id: String,
    pub child_task_id: String,
    pub parent_agent_id: String,
    pub child_agent_id: String,
    pub role_id: String,
    pub permission_profile_id: String,
    pub root_correlation_id: String,
    pub depth: u32,
    pub brief: String,
    pub status: SubagentRunStatus,
    pub result_summary: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub is_untrusted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SubagentRunRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMessageRecord {
    pub id: String,
    pub parent_task_id: String,
    pub subagent_run_id: Option<String>,
    pub from_agent_id: String,
    pub to_agent_id: String,
    pub direction: String,
    pub message_type: String,
    pub content_redacted: String,
    pub is_untrusted: bool,
    pub correlation_id: String,
    pub causation_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SendAgentMessageInput {
    pub caller_task_id: String,
    pub target_run_id: String,
    pub message_type: String,
    pub content: String,
    pub causation_id: Option<String>,
    #[serde(default)]
    pub is_untrusted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentSuccessItem {
    pub run_id: String,
    pub child_task_id: String,
    pub role_id: String,
    pub brief: String,
    pub summary: String,
    pub is_untrusted: bool,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentFailureItem {
    pub run_id: String,
    pub child_task_id: String,
    pub role_id: String,
    pub brief: String,
    pub status: SubagentRunStatus,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentPendingItem {
    pub run_id: String,
    pub child_task_id: String,
    pub role_id: String,
    pub status: SubagentRunStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubagentArtifactRef {
    pub id: String,
    pub task_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub version: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregatedSubagentResults {
    pub parent_task_id: String,
    pub overall_status: String,
    pub succeeded: Vec<SubagentSuccessItem>,
    pub failed: Vec<SubagentFailureItem>,
    pub pending: Vec<SubagentPendingItem>,
    #[serde(default)]
    pub artifacts: Vec<SubagentArtifactRef>,
    pub any_untrusted: bool,
    pub usage_rollup: TaskUsageRollup,
    pub synthesized_summary: String,
}

pub struct OrchestratorInner {
    runtime: AgentRuntimeEngine,
    audit: AuditLogger,
    usage_tracker: UsageTracker,
    budget_checker: ComputeBudgetChecker,
    workspace_write_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    parent_semaphores: Mutex<HashMap<String, Arc<Semaphore>>>,
}

/// Multi-Agent Orchestrator (`E1`–`E9`): bounded subagent delegation, parallel Tokio execution,
/// strict context/workspace/permission isolation, parent-child communication, lifecycle control,
/// result aggregation, and lineage/cost attribution.
#[derive(Clone)]
pub struct OrchestratorService {
    inner: Arc<OrchestratorInner>,
}

impl OrchestratorService {
    pub fn new(
        runtime: AgentRuntimeEngine,
        audit: AuditLogger,
        usage_tracker: UsageTracker,
        budget_checker: ComputeBudgetChecker,
    ) -> Self {
        Self {
            inner: Arc::new(OrchestratorInner {
                runtime,
                audit,
                usage_tracker,
                budget_checker,
                workspace_write_locks: Mutex::new(HashMap::new()),
                parent_semaphores: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn downgrade(&self) -> Weak<OrchestratorInner> {
        Arc::downgrade(&self.inner)
    }

    pub fn from_weak(weak: &Weak<OrchestratorInner>) -> Result<Self> {
        weak.upgrade()
            .map(|inner| Self { inner })
            .ok_or_else(|| CraftoriaError::Internal("orchestrator has been shut down".into()))
    }

    /// Return a child `CancellationToken` linked to `task_id`'s active steering token, if active.
    pub async fn parent_cancel_token(&self, task_id: &str) -> CancellationToken {
        if let Some(handle) = self.inner.runtime.steering().get_by_task(task_id).await {
            handle.cancel_token.child_token()
        } else {
            CancellationToken::new()
        }
    }

    /// Spawn a scoped subagent run (`E1`, `E3`, `E4`, `E9`), enforcing non-escalation and depth bounds.
    pub async fn delegate(&self, input: DelegateSubagentInput) -> Result<SpawnedSubagent> {
        let prepared = self.validate_and_prepare_delegation(&input).await?;
        let spawned = self.persist_and_launch_subagent(prepared).await?;
        Ok(spawned)
    }

    /// Spawn a scoped subagent run and await its completion or failure (`E1`, `E7`, `E8`).
    pub async fn delegate_and_wait(
        &self,
        input: DelegateSubagentInput,
        cancel: CancellationToken,
    ) -> Result<(SpawnedSubagent, SubagentRunRecord)> {
        let spawned = self.delegate(input).await?;
        let timeout_secs = self.inner.runtime.runtime_cfg().subagent_timeout_secs;
        let run = self
            .await_subagent_run(&spawned.subagent_run_id, timeout_secs, cancel)
            .await?;
        Ok((spawned, run))
    }

    /// Execute multiple independent subagent delegations concurrently on Tokio (`E2`)
    /// and synthesize results including partial failures (`E8`).
    pub async fn delegate_parallel(
        &self,
        parent_task_id: &str,
        items: Vec<DelegateSubagentInput>,
        fail_fast: bool,
        correlation_id: &str,
        cancel: CancellationToken,
    ) -> Result<AggregatedSubagentResults> {
        if items.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_DELEGATION_BATCH",
                "delegate_parallel requires at least one subagent task",
            ));
        }

        // Validate ALL delegations upfront before spawning any child (`E1`, `E2`, `E9`).
        let mut prepared_items = Vec::with_capacity(items.len());
        for mut item in items {
            item.parent_task_id = parent_task_id.to_string();
            if item.correlation_id.trim().is_empty() {
                item.correlation_id = correlation_id.to_string();
            }
            prepared_items.push(self.validate_and_prepare_delegation(&item).await?);
        }

        // Identify mutating workspace collisions so read-only / separate-workspace /
        // disjoint-file-scope branches run concurrently, while overlapping writes serialize (`E2`, `E3`).
        let needs_ws_lock = compute_workspace_lock_flags(&prepared_items);

        let parent_sem = self.parent_semaphore_for(parent_task_id).await;
        let timeout_secs = self.inner.runtime.runtime_cfg().subagent_timeout_secs;

        let batch_cancel = CancellationToken::new();
        let mut join_set: JoinSet<Result<(String, SubagentRunRecord)>> = JoinSet::new();
        let mut spawned_run_ids = Vec::with_capacity(prepared_items.len());

        struct ParallelBranchLaunch {
            spawned: SpawnedSubagent,
            lock_ws: Option<String>,
            model_override: Option<String>,
            max_iterations: Option<u32>,
        }

        // Persist records upfront so lineage & run IDs exist atomically in SQLite,
        // then acquire workspace write lock BEFORE shared per-parent concurrency permit
        // so lock waiters never starve concurrent read-only/disjoint branches (`E2`).
        let mut to_execute = Vec::with_capacity(prepared_items.len());
        for (idx, prep) in prepared_items.into_iter().enumerate() {
            let lock_ws: Option<String> = if needs_ws_lock[idx] {
                prep.effective_workspace_id.clone()
            } else {
                None
            };
            let model_override = prep.effective_model_id.clone();
            let max_iterations = prep.max_iterations;
            let spawned = self.persist_subagent_record(&prep).await?;
            spawned_run_ids.push(spawned.subagent_run_id.clone());
            to_execute.push(ParallelBranchLaunch {
                spawned,
                lock_ws,
                model_override,
                max_iterations,
            });
        }

        for ParallelBranchLaunch {
            spawned,
            lock_ws,
            model_override,
            max_iterations,
        } in to_execute
        {
            let svc = self.clone();
            let sem = parent_sem.clone();
            let parent_cancel = cancel.clone();
            let sib_cancel = batch_cancel.clone();
            join_set.spawn(async move {
                let _ws_guard = if let Some(ref ws_id) = lock_ws {
                    let mutex = svc.workspace_lock_for(ws_id).await;
                    tokio::select! {
                        biased;
                        _ = parent_cancel.cancelled() => {
                            let _ = svc
                                .inner
                                .runtime
                                .cancel_task(&spawned.child_task_id, &spawned.root_correlation_id)
                                .await;
                            return Err(CraftoriaError::conflict(
                                "SUBAGENT_CANCELLED",
                                "subagent cancelled while waiting for workspace write lock",
                            ));
                        }
                        _ = sib_cancel.cancelled() => {
                            let _ = svc
                                .inner
                                .runtime
                                .cancel_task(&spawned.child_task_id, &spawned.root_correlation_id)
                                .await;
                            return Err(CraftoriaError::conflict(
                                "SUBAGENT_CANCELLED",
                                "subagent cancelled by fail-fast sibling",
                            ));
                        }
                        guard = mutex.lock_owned() => Some(guard),
                    }
                } else {
                    None
                };

                let _permit = tokio::select! {
                    biased;
                    _ = parent_cancel.cancelled() => {
                        let _ = svc
                            .inner
                            .runtime
                            .cancel_task(&spawned.child_task_id, &spawned.root_correlation_id)
                            .await;
                        return Err(CraftoriaError::conflict(
                            "SUBAGENT_CANCELLED",
                            "subagent cancelled before acquiring concurrency permit",
                        ));
                    }
                    _ = sib_cancel.cancelled() => {
                        let _ = svc
                            .inner
                            .runtime
                            .cancel_task(&spawned.child_task_id, &spawned.root_correlation_id)
                            .await;
                        return Err(CraftoriaError::conflict(
                            "SUBAGENT_CANCELLED",
                            "subagent cancelled by fail-fast sibling",
                        ));
                    }
                    res = sem.acquire_owned() => res.map_err(|_| {
                        CraftoriaError::Internal("parallel subagent semaphore closed".into())
                    })?,
                };

                if parent_cancel.is_cancelled() || sib_cancel.is_cancelled() {
                    let _ = svc
                        .inner
                        .runtime
                        .cancel_task(&spawned.child_task_id, &spawned.root_correlation_id)
                        .await;
                    return Err(CraftoriaError::conflict(
                        "SUBAGENT_CANCELLED",
                        "subagent cancelled before launch",
                    ));
                }

                svc.launch_subagent_worker_unbounded(&spawned, model_override, max_iterations)
                    .await;

                let combined = CancellationToken::new();
                let c1 = combined.clone();
                let p_cancel = parent_cancel.clone();
                let s_cancel = sib_cancel.clone();
                let watcher = tokio::spawn(async move {
                    tokio::select! {
                        _ = p_cancel.cancelled() => c1.cancel(),
                        _ = s_cancel.cancelled() => c1.cancel(),
                    }
                });

                let res = svc
                    .await_subagent_run(&spawned.subagent_run_id, timeout_secs, combined)
                    .await;
                watcher.abort();

                match res {
                    Ok(run) => Ok((spawned.subagent_run_id, run)),
                    Err(err) => {
                        let _ = svc
                            .inner
                            .runtime
                            .fail_task_external(
                                &spawned.child_task_id,
                                "SUBAGENT_EXECUTION_ERROR",
                                &err.client_message(),
                                &spawned.root_correlation_id,
                            )
                            .await;
                        Err(err)
                    }
                }
            });
        }

        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(Ok((_run_id, run))) => {
                    if fail_fast
                        && matches!(
                            run.status,
                            SubagentRunStatus::Failed | SubagentRunStatus::Cancelled
                        )
                    {
                        batch_cancel.cancel();
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    if fail_fast {
                        batch_cancel.cancel();
                    }
                }
            }
        }

        if fail_fast && batch_cancel.is_cancelled() {
            for rid in &spawned_run_ids {
                if let Ok(Some(run)) = self.get_subagent_run(rid).await
                    && !run.status.is_terminal()
                {
                    let _ = self
                        .inner
                        .runtime
                        .cancel_task(&run.child_task_id, correlation_id)
                        .await;
                }
            }
        }

        let policy = if fail_fast {
            PartialFailurePolicy::FailParentOnAnyFailure
        } else {
            PartialFailurePolicy::CompleteWithWarnings
        };
        self.aggregate_results(parent_task_id, Some(&spawned_run_ids), policy, None)
            .await
    }

    /// List direct child (and optionally recursive descendant) `subagent_runs` for `task_id` (`E9`).
    pub async fn list_subagents(
        &self,
        task_id: &str,
        include_descendants: bool,
    ) -> Result<(Vec<SubagentRunRecord>, TaskUsageRollup)> {
        if self
            .inner
            .runtime
            .tasks()
            .get_task(task_id)
            .await?
            .is_none()
        {
            return Err(CraftoriaError::not_found(
                "TASK_NOT_FOUND",
                format!("task '{task_id}' not found"),
            ));
        }

        let runs = self
            .load_subagent_children(task_id, include_descendants, 0)
            .await?;
        let rollup = self
            .inner
            .usage_tracker
            .get_task_usage_rollup(task_id)
            .await?;
        Ok((runs, rollup))
    }

    pub async fn get_subagent_run(&self, run_id: &str) -> Result<Option<SubagentRunRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, parent_task_id, child_task_id, parent_agent_id, child_agent_id,
                   role_id, permission_profile_id, root_correlation_id, depth, brief,
                   status, result_summary, created_at, completed_at
            FROM subagent_runs WHERE id = ?
            "#,
        )
        .bind(run_id)
        .fetch_optional(self.inner.runtime.tasks().db().read_pool())
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(self.hydrate_subagent_row(row).await?))
    }

    /// Send an authorized, backend-mediated message between parent agent and subagent run (`E6`).
    pub async fn send_message(&self, input: SendAgentMessageInput) -> Result<AgentMessageRecord> {
        if input.content.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_AGENT_MESSAGE",
                "agent message content cannot be empty",
            ));
        }
        if !matches!(
            input.message_type.as_str(),
            "brief" | "status_update" | "clarification" | "report" | "error"
        ) {
            return Err(CraftoriaError::validation(
                "INVALID_MESSAGE_TYPE",
                "message_type must be brief, status_update, clarification, report, or error",
            ));
        }

        let run = self
            .get_subagent_run(&input.target_run_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SUBAGENT_RUN_NOT_FOUND",
                    format!("subagent run '{}' not found", input.target_run_id),
                )
            })?;

        // Enforce strict parent <-> child relationship (`E6` / `E9`); peer-to-peer sibling comms disabled.
        let (direction, from_agent_id, to_agent_id) = if input.caller_task_id == run.parent_task_id
        {
            (
                if input.message_type == "clarification" {
                    "clarification"
                } else {
                    "parent_to_child"
                },
                run.parent_agent_id.clone(),
                run.child_agent_id.clone(),
            )
        } else if input.caller_task_id == run.child_task_id {
            (
                if input.message_type == "status_update" {
                    "status_update"
                } else {
                    "child_to_parent"
                },
                run.child_agent_id.clone(),
                run.parent_agent_id.clone(),
            )
        } else {
            let _ = self
                .inner
                .audit
                .record(AuditEntry {
                    actor_type: "agent".to_string(),
                    actor_id: Some(input.caller_task_id.clone()),
                    action: "agent_message".to_string(),
                    target_resource: format!("subagent_run:{}", run.id),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "reason": "unauthorized_peer_or_cross_tree_message",
                    }),
                    correlation_id: Some(run.root_correlation_id.clone()),
                })
                .await;
            return Err(CraftoriaError::forbidden(
                "UNAUTHORIZED_AGENT_MESSAGE",
                "agents may only message direct parent or child subagent runs",
            ));
        };

        if run.status.is_terminal() {
            return Err(CraftoriaError::conflict(
                "TARGET_SUBAGENT_TERMINATED",
                format!(
                    "cannot deliver message to terminated subagent run '{}' ({})",
                    run.id,
                    run.status.as_str()
                ),
            ));
        }

        let db = self.inner.runtime.tasks().db();
        let msg_count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM agent_messages WHERE subagent_run_id = ?")
                .bind(&run.id)
                .fetch_one(db.read_pool())
                .await?;
        if msg_count.0 >= MAX_AGENT_MESSAGES_PER_RUN {
            return Err(CraftoriaError::RateLimited(format!(
                "subagent run '{}' exceeded max message exchange limit ({MAX_AGENT_MESSAGES_PER_RUN})",
                run.id
            )));
        }

        if let Some(ref cid) = input.causation_id {
            let valid_cause: Option<(String,)> = sqlx::query_as(
                "SELECT id FROM agent_messages WHERE id = ? AND subagent_run_id = ?",
            )
            .bind(cid)
            .bind(&run.id)
            .fetch_optional(db.read_pool())
            .await?;
            if valid_cause.is_none() {
                return Err(CraftoriaError::validation(
                    "INVALID_CAUSATION_ID",
                    "causation_id must reference an existing message on the same subagent run",
                ));
            }
        }

        let scrubbed = self.inner.runtime.redactor().redact_str(&input.content);
        let untrusted_tools: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*)
            FROM tool_executions te
            INNER JOIN tools t ON t.id = te.tool_id
            WHERE te.task_id = ?
              AND COALESCE(json_extract(t.config_json, '$.untrusted_output'), 0) = 1
            "#,
        )
        .bind(&input.caller_task_id)
        .fetch_one(db.read_pool())
        .await?;
        let untrusted_prior: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*)
            FROM agent_messages
            WHERE (parent_task_id = ? OR subagent_run_id = ?)
              AND is_untrusted = 1
            "#,
        )
        .bind(&input.caller_task_id)
        .bind(&run.id)
        .fetch_one(db.read_pool())
        .await?;
        let effective_untrusted = input.is_untrusted
            || untrusted_tools.0 > 0
            || untrusted_prior.0 > 0
            || scrubbed.contains("<<<CRAFTORIA_UNTRUSTED_CONTENT")
            || contains_suspicious_override(&scrubbed);

        let msg_id = format!("amsg_{}", new_id());
        let now = now_utc_iso();
        let ev_name = if direction == "parent_to_child" || direction == "clarification" {
            "subagent.delegated"
        } else {
            "subagent.status_changed"
        };

        let envelope = EventEnvelope::new(
            ev_name,
            "orchestrator",
            SourceDomain::Agent,
            run.id.clone(),
            run.root_correlation_id.clone(),
            input.causation_id.clone(),
            serde_json::json!({
                "message_id": msg_id,
                "subagent_run_id": run.id,
                "parent_task_id": run.parent_task_id,
                "from_agent_id": from_agent_id,
                "to_agent_id": to_agent_id,
                "direction": direction,
                "message_type": input.message_type,
                "is_untrusted": effective_untrusted,
            }),
        );

        let mut tx = db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO agent_messages (
                id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id,
                direction, message_type, content_redacted, is_untrusted,
                correlation_id, causation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&msg_id)
        .bind(&run.parent_task_id)
        .bind(&run.id)
        .bind(&from_agent_id)
        .bind(&to_agent_id)
        .bind(direction)
        .bind(&input.message_type)
        .bind(&scrubbed)
        .bind(if effective_untrusted { 1i64 } else { 0i64 })
        .bind(&run.root_correlation_id)
        .bind(&input.causation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(&run.parent_task_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, causation_id, created_at
            ) VALUES (?, ?, ?, ?, NULL, NULL, ?, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(&run.parent_task_id)
        .bind(next_seq.0)
        .bind(ev_name)
        .bind(
            serde_json::json!({
                "message_id": msg_id,
                "subagent_run_id": run.id,
                "direction": direction,
                "message_type": input.message_type,
                "is_untrusted": effective_untrusted,
            })
            .to_string(),
        )
        .bind(&run.root_correlation_id)
        .bind(&input.causation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        insert_outbox_event(&mut tx, &envelope).await?;
        tx.commit().await?;

        self.inner.runtime.events().publish(envelope);

        // Deliver live agent messages to active target runtime steering channel in BOTH directions (`E6`, `F-21`).
        let target_task_id = if input.caller_task_id == run.parent_task_id {
            &run.child_task_id
        } else {
            &run.parent_task_id
        };
        if let Some(handle) = self
            .inner
            .runtime
            .steering()
            .get_by_task(target_task_id)
            .await
        {
            let delivered = if effective_untrusted {
                wrap_untrusted_content("agent_message", &msg_id, &scrubbed)
            } else {
                scrubbed.clone()
            };
            let sig = if input.message_type == "clarification" {
                SteeringSignal::Clarify(delivered)
            } else {
                SteeringSignal::Redirect(delivered)
            };
            let _ = handle.steer_tx.send(sig).await;
        }

        Ok(AgentMessageRecord {
            id: msg_id,
            parent_task_id: run.parent_task_id,
            subagent_run_id: Some(run.id),
            from_agent_id,
            to_agent_id,
            direction: direction.to_string(),
            message_type: input.message_type,
            content_redacted: scrubbed,
            is_untrusted: effective_untrusted,
            correlation_id: run.root_correlation_id,
            causation_id: input.causation_id,
            created_at: now,
        })
    }

    /// Retrieve persisted inter-agent communication records for `K9` Debugging inspection (`AC-E6-001`).
    pub async fn list_messages_for_task(&self, task_id: &str) -> Result<Vec<AgentMessageRecord>> {
        if self
            .inner
            .runtime
            .tasks()
            .get_task(task_id)
            .await?
            .is_none()
        {
            return Err(CraftoriaError::not_found(
                "TASK_NOT_FOUND",
                format!("task '{task_id}' not found"),
            ));
        }

        let rows = sqlx::query(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id,
                   direction, message_type, content_redacted, is_untrusted,
                   correlation_id, causation_id, created_at
            FROM agent_messages
            WHERE parent_task_id IN (SELECT id FROM task_tree)
               OR subagent_run_id IN (SELECT id FROM subagent_runs WHERE child_task_id = ?)
            ORDER BY created_at ASC, id ASC
            "#,
        )
        .bind(task_id)
        .bind(task_id)
        .fetch_all(self.inner.runtime.tasks().db().read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| AgentMessageRecord {
                id: r.get("id"),
                parent_task_id: r.get("parent_task_id"),
                subagent_run_id: r.get("subagent_run_id"),
                from_agent_id: r.get("from_agent_id"),
                to_agent_id: r.get("to_agent_id"),
                direction: r.get("direction"),
                message_type: r.get("message_type"),
                content_redacted: r.get("content_redacted"),
                is_untrusted: r.get::<i64, _>("is_untrusted") == 1,
                correlation_id: r.get("correlation_id"),
                causation_id: r.get("causation_id"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    /// Collect and synthesize outputs & failure reports across child `subagent_runs` (`E8`, `AC-E8-001`).
    pub async fn aggregate_results(
        &self,
        parent_task_id: &str,
        run_ids: Option<&[String]>,
        policy: PartialFailurePolicy,
        token_budget: Option<usize>,
    ) -> Result<AggregatedSubagentResults> {
        let Some(parent_task) = self.inner.runtime.tasks().get_task(parent_task_id).await? else {
            return Err(CraftoriaError::not_found(
                "TASK_NOT_FOUND",
                format!("task '{parent_task_id}' not found"),
            ));
        };

        let (all_children, usage_rollup) = self.list_subagents(parent_task_id, false).await?;
        let filtered: Vec<SubagentRunRecord> = match run_ids {
            Some(ids) => all_children
                .into_iter()
                .filter(|r| ids.contains(&r.id))
                .collect(),
            None => all_children,
        };

        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        let mut pending = Vec::new();
        let mut child_task_ids = Vec::with_capacity(filtered.len());
        let mut any_untrusted = false;

        let redactor = self.inner.runtime.redactor();

        for r in filtered {
            child_task_ids.push(r.child_task_id.clone());
            match r.status {
                SubagentRunStatus::Completed => {
                    if r.is_untrusted {
                        any_untrusted = true;
                    }
                    let raw = r
                        .result_summary
                        .unwrap_or_else(|| "Completed without summary.".to_string());
                    let scrubbed = redactor.redact_str(&raw);
                    let final_text = if r.is_untrusted {
                        wrap_untrusted_content("subagent", &r.id, &scrubbed)
                    } else {
                        scrubbed
                    };
                    succeeded.push(SubagentSuccessItem {
                        run_id: r.id,
                        child_task_id: r.child_task_id,
                        role_id: r.role_id,
                        brief: r.brief,
                        summary: final_text,
                        is_untrusted: r.is_untrusted,
                        input_tokens: r.input_tokens,
                        output_tokens: r.output_tokens,
                        estimated_cost_micro_usd: r.estimated_cost_micro_usd,
                    });
                }
                SubagentRunStatus::Failed | SubagentRunStatus::Cancelled => {
                    let err_txt = r.result_summary.unwrap_or_else(|| {
                        format!("subagent ended with status {}", r.status.as_str())
                    });
                    failed.push(SubagentFailureItem {
                        run_id: r.id,
                        child_task_id: r.child_task_id,
                        role_id: r.role_id,
                        brief: r.brief,
                        status: r.status,
                        error: redactor.redact_str(&err_txt),
                    });
                }
                other => {
                    pending.push(SubagentPendingItem {
                        run_id: r.id,
                        child_task_id: r.child_task_id,
                        role_id: r.role_id,
                        status: other,
                    });
                }
            }
        }

        let overall_status = if !pending.is_empty() {
            "in_progress".to_string()
        } else if !failed.is_empty() && !succeeded.is_empty() {
            "partial_failure".to_string()
        } else if !failed.is_empty() {
            "failed".to_string()
        } else {
            "completed".to_string()
        };

        let mut sections = Vec::new();
        sections.push(format!(
            "Subagent Aggregation Status: {} (succeeded={}, failed={}, pending={})",
            overall_status,
            succeeded.len(),
            failed.len(),
            pending.len()
        ));

        if !succeeded.is_empty() {
            sections.push("## Succeeded Subagent Findings".to_string());
            for item in &succeeded {
                sections.push(format!(
                    "- [{} | role={}] {}\n{}",
                    item.run_id, item.role_id, item.brief, item.summary
                ));
            }
        }

        if !failed.is_empty() {
            sections.push("## Failed / Cancelled Subagents (Action Required)".to_string());
            for item in &failed {
                sections.push(format!(
                    "- FAILED [{} | role={} | status={}] {}: {}",
                    item.run_id,
                    item.role_id,
                    item.status.as_str(),
                    item.brief,
                    item.error
                ));
            }
        }

        if !pending.is_empty() {
            sections.push("## Pending Subagents".to_string());
            for item in &pending {
                sections.push(format!(
                    "- [{} | role={}] status={}",
                    item.run_id,
                    item.role_id,
                    item.status.as_str()
                ));
            }
        }

        let mut artifacts = Vec::new();
        let db = self.inner.runtime.tasks().db();
        if !child_task_ids.is_empty() {
            let placeholders = vec!["?"; child_task_ids.len()].join(",");
            let sql = format!(
                "SELECT id, task_id, filename, mime_type, size_bytes, version, created_at \
                 FROM artifacts WHERE task_id IN ({placeholders}) ORDER BY created_at ASC, id ASC"
            );
            let mut q = sqlx::query(&sql);
            for cid in &child_task_ids {
                q = q.bind(cid);
            }
            let art_rows = q.fetch_all(db.read_pool()).await?;
            for ar in art_rows {
                artifacts.push(SubagentArtifactRef {
                    id: ar.get("id"),
                    task_id: ar.get("task_id"),
                    filename: ar.get("filename"),
                    mime_type: ar.get("mime_type"),
                    size_bytes: ar.get("size_bytes"),
                    version: ar.get("version"),
                    created_at: ar.get("created_at"),
                });
            }
        }

        if !artifacts.is_empty() {
            sections.push("## Generated Artifacts".to_string());
            for a in &artifacts {
                sections.push(format!(
                    "- [{} | task={}] {} ({}, {} bytes, v{})",
                    a.id, a.task_id, a.filename, a.mime_type, a.size_bytes, a.version
                ));
            }
        }

        let budget = token_budget.unwrap_or(4096).max(256);
        let (synthesized_summary, _) = truncate_text_to_tokens(&sections.join("\n"), budget);

        let now = now_utc_iso();
        let agg_evt = EventEnvelope::new(
            "subagent.result_aggregated",
            "orchestrator",
            SourceDomain::Agent,
            parent_task_id.to_string(),
            parent_task.correlation_id.clone(),
            None,
            serde_json::json!({
                "parent_task_id": parent_task_id,
                "overall_status": overall_status,
                "succeeded_count": succeeded.len(),
                "failed_count": failed.len(),
                "pending_count": pending.len(),
                "artifact_count": artifacts.len(),
                "any_untrusted": any_untrusted,
            }),
        );

        let mut tx = db.begin_write().await?;
        let next_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(parent_task_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, created_at
            ) VALUES (?, ?, ?, 'subagent.result_aggregated', NULL, NULL, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(parent_task_id)
        .bind(next_seq.0)
        .bind(
            serde_json::json!({
                "overall_status": overall_status,
                "succeeded_count": succeeded.len(),
                "failed_count": failed.len(),
            })
            .to_string(),
        )
        .bind(&parent_task.correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        insert_outbox_event(&mut tx, &agg_evt).await?;
        tx.commit().await?;

        self.inner.runtime.events().publish(agg_evt);

        if policy == PartialFailurePolicy::FailParentOnAnyFailure
            && !failed.is_empty()
            && !parent_task.status.is_terminal()
        {
            let _ = self
                .inner
                .runtime
                .fail_task_external(
                    parent_task_id,
                    "PARTIAL_SUBAGENT_FAILURE",
                    &synthesized_summary,
                    &parent_task.correlation_id,
                )
                .await;
        }

        Ok(AggregatedSubagentResults {
            parent_task_id: parent_task_id.to_string(),
            overall_status,
            succeeded,
            failed,
            pending,
            artifacts,
            any_untrusted,
            usage_rollup,
            synthesized_summary,
        })
    }

    async fn validate_and_prepare_delegation(
        &self,
        input: &DelegateSubagentInput,
    ) -> Result<PreparedDelegation> {
        if input.role_id.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_ROLE_ID",
                "subagent role_id cannot be empty",
            ));
        }
        if input.brief.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_BRIEF",
                "subagent delegation brief cannot be empty",
            ));
        }

        let parent_task = self
            .inner
            .runtime
            .tasks()
            .get_task(&input.parent_task_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "TASK_NOT_FOUND",
                    format!("parent task '{}' not found", input.parent_task_id),
                )
            })?;

        if parent_task.status.is_terminal() {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!(
                    "cannot delegate from terminal task '{}' ({})",
                    parent_task.id,
                    parent_task.status.as_str()
                ),
            ));
        }

        let parent_agent = self
            .inner
            .runtime
            .agents()
            .get_agent(&parent_task.agent_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("AGENT_NOT_FOUND", "parent agent missing"))?;

        let parent_role = self
            .inner
            .runtime
            .agents()
            .get_role(&parent_agent.role_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found("ROLE_NOT_FOUND", "parent agent role missing")
            })?;

        let target_role = self
            .inner
            .runtime
            .agents()
            .get_role(&input.role_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::validation(
                    "ROLE_NOT_FOUND",
                    format!("target role '{}' does not exist", input.role_id),
                )
            })?;

        // Check depth limit & preserve `root_correlation_id` (`E9`, `K1`).
        let db = self.inner.runtime.tasks().db();
        let parent_sub_row = sqlx::query(
            "SELECT depth, root_correlation_id FROM subagent_runs WHERE child_task_id = ?",
        )
        .bind(&parent_task.id)
        .fetch_optional(db.read_pool())
        .await?;

        let (depth, root_correlation_id) = match parent_sub_row {
            Some(r) => {
                let d = r.get::<i64, _>("depth") as u32;
                let rc: String = r.get("root_correlation_id");
                (d + 1, rc)
            }
            None => (1u32, parent_task.correlation_id.clone()),
        };

        let max_depth = self.inner.runtime.runtime_cfg().max_delegation_depth;
        if depth > max_depth {
            return Err(CraftoriaError::validation(
                "DELEGATION_DEPTH_EXCEEDED",
                format!(
                    "subagent delegation depth {depth} exceeds configured max_delegation_depth ({max_depth})"
                ),
            ));
        }

        // Enforce workspace boundary non-escalation (`E1`, `AC-E1-002`, `I6`).
        let effective_workspace_id = match &input.workspace_id {
            Some(req_ws) => {
                if parent_task.workspace_id.as_deref() != Some(req_ws.as_str()) {
                    let _ = self
                        .inner
                        .audit
                        .record(AuditEntry {
                            actor_type: "agent".to_string(),
                            actor_id: Some(parent_agent.id.clone()),
                            action: "subagent_delegation".to_string(),
                            target_resource: format!("workspace:{req_ws}"),
                            outcome: "deny".to_string(),
                            metadata: serde_json::json!({
                                "parent_task_id": parent_task.id,
                                "parent_workspace_id": parent_task.workspace_id,
                                "requested_workspace_id": req_ws,
                            }),
                            correlation_id: Some(root_correlation_id.clone()),
                        })
                        .await;
                    self.inner.runtime.events().publish(EventEnvelope::new(
                        "security.policy_denied",
                        "security-svc",
                        SourceDomain::Security,
                        parent_task.id.clone(),
                        root_correlation_id.clone(),
                        None,
                        serde_json::json!({
                            "parent_task_id": parent_task.id,
                            "reason": "workspace boundary violation on subagent delegation",
                            "requested_workspace_id": req_ws,
                        }),
                    ));
                    return Err(CraftoriaError::forbidden(
                        "WORKSPACE_BOUNDARY_VIOLATION",
                        format!(
                            "subagent cannot access workspace '{req_ws}' outside parent task boundary"
                        ),
                    ));
                }
                Some(req_ws.clone())
            }
            None => parent_task.workspace_id.clone(),
        };

        let mut effective_file_scope = Vec::with_capacity(input.file_scope.len());
        for entry in &input.file_scope {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_FILE_SCOPE",
                    "file_scope entries cannot be empty",
                ));
            }
            effective_file_scope.push(trimmed.to_string());
        }

        if let Some(ref ws_id) = effective_workspace_id {
            let ws_root = self
                .inner
                .runtime
                .workspaces()
                .get_workspace_root(ws_id)
                .await?;
            let Some(root_path) = ws_root else {
                return Err(CraftoriaError::not_found(
                    "WORKSPACE_NOT_FOUND",
                    format!("workspace '{ws_id}' not found"),
                ));
            };
            for entry in &effective_file_scope {
                canonicalize_in_workspace(&root_path, entry, true)?;
            }

            // Enforce & inherit parent `file_scope` so nested delegations cannot widen write scope (`E3`).
            let parent_scope_layers = self
                .collect_task_file_scope_layers(&parent_task.id, &parent_agent)
                .await?;
            if !parent_scope_layers.is_empty() {
                if effective_file_scope.is_empty() {
                    effective_file_scope = parent_scope_layers[0].clone();
                } else {
                    let root_canon = std::fs::canonicalize(&root_path).map_err(|e| {
                        CraftoriaError::validation(
                            "INVALID_WORKSPACE_PATH",
                            format!("workspace root cannot be resolved: {e}"),
                        )
                    })?;
                    for child_entry in &effective_file_scope {
                        let child_canon = canonicalize_in_workspace(&root_path, child_entry, true)?;
                        let child_rel = child_canon.strip_prefix(&root_canon).map_err(|_| {
                            CraftoriaError::forbidden(
                                "FILE_SCOPE_VIOLATION",
                                format!("file_scope '{child_entry}' escapes workspace"),
                            )
                        })?;
                        for layer in &parent_scope_layers {
                            let covered = layer.iter().try_fold(false, |acc, p_entry| {
                                if acc {
                                    Ok(true)
                                } else {
                                    path_matches_scope_entry(
                                        &root_path,
                                        &root_canon,
                                        child_rel,
                                        p_entry,
                                    )
                                }
                            })?;
                            if !covered {
                                return Err(CraftoriaError::forbidden(
                                    "FILE_SCOPE_VIOLATION",
                                    format!(
                                        "requested file_scope '{child_entry}' exceeds parent file_scope boundary"
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
        } else {
            let parent_scope_layers = self
                .collect_task_file_scope_layers(&parent_task.id, &parent_agent)
                .await?;
            if !parent_scope_layers.is_empty() && effective_file_scope.is_empty() {
                effective_file_scope = parent_scope_layers[0].clone();
            }
        }

        // Enforce W42 Compute Budget before spawning (`FR-E2-002`).
        if let BudgetCheckOutcome::Exceeded { reason, .. } = self
            .inner
            .budget_checker
            .check(
                &parent_task.id,
                &parent_agent.id,
                effective_workspace_id.as_deref(),
            )
            .await?
        {
            return Err(CraftoriaError::conflict("COMPUTE_BUDGET_EXCEEDED", reason));
        }

        // Resolve parent's effective permission profile across the ancestor chain & enforce `E1 <= parent`.
        let parent_effective_profile = self
            .inner
            .runtime
            .resolve_effective_profile_for_task(&parent_task.id)
            .await?;
        let Some(parent_prof) = parent_effective_profile else {
            return Err(CraftoriaError::forbidden(
                "PERMISSION_ESCALATION_DENIED",
                "parent permission profile is missing or invalid (fail-closed)",
            ));
        };
        let _ = parent_role;

        let known_tools: Vec<String> = self
            .inner
            .runtime
            .tools_registry()
            .list_all(None)
            .await?
            .into_iter()
            .map(|t| t.name)
            .collect();

        let parent_fallback_profile_id = self
            .resolve_strictest_persisted_profile_id(&parent_task.id, &parent_agent)
            .await?;

        let chosen_profile_id = if let Some(req_prof_id) = &input.permission_profile_id {
            let Some(req_prof) = self
                .inner
                .runtime
                .permissions()
                .load_profile(req_prof_id)
                .await?
            else {
                return Err(CraftoriaError::validation(
                    "INVALID_PERMISSION_PROFILE",
                    format!("permission profile '{req_prof_id}' does not exist"),
                ));
            };

            if is_profile_broader(&req_prof, &parent_prof, &known_tools) {
                let _ = self
                    .inner
                    .audit
                    .record(AuditEntry {
                        actor_type: "agent".to_string(),
                        actor_id: Some(parent_agent.id.clone()),
                        action: "subagent_delegation".to_string(),
                        target_resource: format!("permission_profile:{req_prof_id}"),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({
                            "parent_task_id": parent_task.id,
                            "parent_profile_id": parent_fallback_profile_id,
                            "requested_profile_id": req_prof_id,
                        }),
                        correlation_id: Some(root_correlation_id.clone()),
                    })
                    .await;
                self.inner.runtime.events().publish(EventEnvelope::new(
                    "security.policy_denied",
                    "security-svc",
                    SourceDomain::Security,
                    parent_task.id.clone(),
                    root_correlation_id.clone(),
                    None,
                    serde_json::json!({
                        "parent_task_id": parent_task.id,
                        "reason": "subagent requested permission profile broader than parent",
                        "requested_profile_id": req_prof_id,
                    }),
                ));
                return Err(CraftoriaError::forbidden(
                    "PERMISSION_ESCALATION_DENIED",
                    format!(
                        "subagent permission profile '{req_prof_id}' exceeds parent permission boundary"
                    ),
                ));
            }
            req_prof.id
        } else if let Some(role_prof_id) = &target_role.default_profile_id {
            let Some(role_prof) = self
                .inner
                .runtime
                .permissions()
                .load_profile(role_prof_id)
                .await?
            else {
                return Err(CraftoriaError::validation(
                    "INVALID_PERMISSION_PROFILE",
                    format!(
                        "role '{}' references missing default permission profile '{role_prof_id}'",
                        target_role.id
                    ),
                ));
            };

            if !is_profile_broader(&role_prof, &parent_prof, &known_tools) {
                role_prof.id
            } else {
                // Role default profile exceeds parent boundary: clamp consistently to strictest parent profile.
                parent_fallback_profile_id
            }
        } else {
            parent_fallback_profile_id
        };

        let chosen_prof = self
            .inner
            .runtime
            .permissions()
            .load_profile(&chosen_profile_id)
            .await?;
        let effective_prof = chosen_prof.as_ref().and_then(|cp| {
            intersect_profiles(&[cp, &parent_prof], target_role.allowed_tools.as_deref())
        });
        let explicit_read_only = input.read_only.unwrap_or(false);
        let is_read_only = input.read_only.unwrap_or_else(|| {
            effective_prof
                .as_ref()
                .map(|p| {
                    p.name == "Restricted"
                        || p.default_risk_policy == crate::core::types::DefaultRiskPolicy::DenyAll
                })
                .unwrap_or(true)
        });

        let effective_model_id = input
            .explicit_model_id
            .clone()
            .or_else(|| target_role.default_model_id.clone())
            .or_else(|| parent_agent.preferred_model_id.clone());

        Ok(PreparedDelegation {
            parent_task_id: parent_task.id,
            parent_agent_id: parent_agent.id,
            role_id: target_role.id,
            role_name: target_role.name,
            brief: input.brief.clone(),
            effective_workspace_id,
            chosen_profile_id,
            effective_model_id,
            max_iterations: input.max_iterations,
            root_correlation_id,
            depth,
            explicit_read_only,
            is_read_only,
            file_scope: effective_file_scope,
        })
    }

    async fn persist_and_launch_subagent(
        &self,
        prep: PreparedDelegation,
    ) -> Result<SpawnedSubagent> {
        let spawned = self.persist_subagent_record(&prep).await?;
        self.launch_subagent_worker_bounded(&spawned, prep.effective_model_id, prep.max_iterations)
            .await;
        Ok(spawned)
    }

    async fn persist_subagent_record(&self, prep: &PreparedDelegation) -> Result<SpawnedSubagent> {
        let run_id = format!("sub_{}", new_id());
        let child_agent_id = format!("ag_sub_{}", new_id());
        let child_session_id = format!("sess_sub_{}", new_id());
        let child_task_id = format!("tsk_{}", new_id());
        let now = now_utc_iso();

        let prompt_with_scope = if prep.file_scope.is_empty() {
            prep.brief.clone()
        } else {
            format!(
                "{}\n\n[ASSIGNED FILE SCOPE] Restrict modifications to: {}",
                prep.brief,
                prep.file_scope.join(", ")
            )
        };
        let brief_redacted = self.inner.runtime.redactor().redact_str(&prompt_with_scope);

        let child_cfg = serde_json::json!({
            "is_subagent": true,
            "parent_agent_id": prep.parent_agent_id,
            "parent_task_id": prep.parent_task_id,
            "subagent_run_id": run_id,
            "file_scope": prep.file_scope,
            "explicit_read_only": prep.explicit_read_only,
        });
        let child_cfg_str = serde_json::to_string(&child_cfg)
            .map_err(|e| CraftoriaError::Internal(format!("serialize child cfg: {e}")))?;

        let spawned_evt = EventEnvelope::new(
            "subagent.spawned",
            "orchestrator",
            SourceDomain::Agent,
            run_id.clone(),
            prep.root_correlation_id.clone(),
            None,
            serde_json::json!({
                "subagent_run_id": run_id,
                "parent_task_id": prep.parent_task_id,
                "child_task_id": child_task_id,
                "parent_agent_id": prep.parent_agent_id,
                "child_agent_id": child_agent_id,
                "role_id": prep.role_id,
                "permission_profile_id": prep.chosen_profile_id,
                "workspace_id": prep.effective_workspace_id,
                "depth": prep.depth,
                "status": "CREATED",
            }),
        );

        let brief_msg_id = format!("amsg_{}", new_id());
        let delegated_evt = EventEnvelope::new(
            "subagent.delegated",
            "orchestrator",
            SourceDomain::Agent,
            run_id.clone(),
            prep.root_correlation_id.clone(),
            Some(spawned_evt.event_id.clone()),
            serde_json::json!({
                "message_id": brief_msg_id,
                "subagent_run_id": run_id,
                "parent_task_id": prep.parent_task_id,
                "child_task_id": child_task_id,
                "from_agent_id": prep.parent_agent_id,
                "to_agent_id": child_agent_id,
                "direction": "parent_to_child",
                "message_type": "brief",
            }),
        );

        let db = self.inner.runtime.tasks().db();
        let mut tx = db.begin_write().await?;

        // 1. Isolated ephemeral subagent identity (`E3`)
        sqlx::query(
            r#"
            INSERT INTO agents (
                id, name, role_id, workspace_id, permission_profile_id,
                preferred_model_id, config_json, status, enabled, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'idle', 1, ?, ?)
            "#,
        )
        .bind(&child_agent_id)
        .bind(format!("subagent-{}", run_id))
        .bind(&prep.role_id)
        .bind(&prep.effective_workspace_id)
        .bind(&prep.chosen_profile_id)
        .bind(&prep.effective_model_id)
        .bind(&child_cfg_str)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        // 2. Isolated subagent session (`E3`, `B4`)
        sqlx::query(
            r#"
            INSERT INTO sessions (
                id, title, agent_id, workspace_id, status, created_at, updated_at
            ) VALUES (?, ?, ?, ?, 'active', ?, ?)
            "#,
        )
        .bind(&child_session_id)
        .bind(format!("Subagent ({})", prep.role_name))
        .bind(&child_agent_id)
        .bind(&prep.effective_workspace_id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO messages (
                id, session_id, task_id, seq_no, role, content_redacted, created_at
            ) VALUES (?, ?, NULL, 0, 'user', ?, ?)
            "#,
        )
        .bind(format!("msg_{}", new_id()))
        .bind(&child_session_id)
        .bind(&brief_redacted)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        // 3. Child task (`E9`)
        sqlx::query(
            r#"
            INSERT INTO tasks (
                id, session_id, agent_id, workspace_id, parent_task_id,
                correlation_id, prompt_redacted, status, iteration_count,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 'CREATED', 0, ?, ?)
            "#,
        )
        .bind(&child_task_id)
        .bind(&child_session_id)
        .bind(&child_agent_id)
        .bind(&prep.effective_workspace_id)
        .bind(&prep.parent_task_id)
        .bind(&prep.root_correlation_id)
        .bind(&brief_redacted)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, created_at
            ) VALUES (?, ?, 0, 'task.created', NULL, 'CREATED', ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(&child_task_id)
        .bind(
            serde_json::json!({
                "agent_id": child_agent_id,
                "parent_task_id": prep.parent_task_id,
                "subagent_run_id": run_id,
            })
            .to_string(),
        )
        .bind(&prep.root_correlation_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        // 4. `subagent_runs` lineage record (`E1`, `E9`)
        sqlx::query(
            r#"
            INSERT INTO subagent_runs (
                id, parent_task_id, child_task_id, parent_agent_id, child_agent_id,
                role_id, permission_profile_id, root_correlation_id, depth, brief,
                status, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'CREATED', ?)
            "#,
        )
        .bind(&run_id)
        .bind(&prep.parent_task_id)
        .bind(&child_task_id)
        .bind(&prep.parent_agent_id)
        .bind(&child_agent_id)
        .bind(&prep.role_id)
        .bind(&prep.chosen_profile_id)
        .bind(&prep.root_correlation_id)
        .bind(prep.depth as i64)
        .bind(&brief_redacted)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        // 5. Persisted `E6` delegation brief message
        sqlx::query(
            r#"
            INSERT INTO agent_messages (
                id, parent_task_id, subagent_run_id, from_agent_id, to_agent_id,
                direction, message_type, content_redacted, is_untrusted,
                correlation_id, causation_id, created_at
            ) VALUES (?, ?, ?, ?, ?, 'parent_to_child', 'brief', ?, 0, ?, ?, ?)
            "#,
        )
        .bind(&brief_msg_id)
        .bind(&prep.parent_task_id)
        .bind(&run_id)
        .bind(&prep.parent_agent_id)
        .bind(&child_agent_id)
        .bind(&brief_redacted)
        .bind(&prep.root_correlation_id)
        .bind(&spawned_evt.event_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        // 6. Parent task event + transactional outbox
        let parent_seq: (i64,) = sqlx::query_as(
            "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
        )
        .bind(&prep.parent_task_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO task_events (
                id, task_id, seq_no, event_type, from_status, to_status,
                payload_json, correlation_id, causation_id, created_at
            ) VALUES (?, ?, ?, 'subagent.spawned', NULL, NULL, ?, ?, ?, ?)
            "#,
        )
        .bind(format!("te_{}", new_id()))
        .bind(&prep.parent_task_id)
        .bind(parent_seq.0)
        .bind(
            serde_json::json!({
                "subagent_run_id": run_id,
                "child_task_id": child_task_id,
                "role_id": prep.role_id,
                "depth": prep.depth,
            })
            .to_string(),
        )
        .bind(&prep.root_correlation_id)
        .bind(&spawned_evt.event_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        insert_outbox_event(&mut tx, &spawned_evt).await?;
        insert_outbox_event(&mut tx, &delegated_evt).await?;
        tx.commit().await?;

        let bus = self.inner.runtime.events();
        bus.publish(spawned_evt);
        bus.publish(delegated_evt);

        Ok(SpawnedSubagent {
            subagent_run_id: run_id,
            child_task_id,
            parent_task_id: prep.parent_task_id.clone(),
            parent_agent_id: prep.parent_agent_id.clone(),
            child_agent_id,
            child_session_id,
            role_id: prep.role_id.clone(),
            permission_profile_id: prep.chosen_profile_id.clone(),
            workspace_id: prep.effective_workspace_id.clone(),
            root_correlation_id: prep.root_correlation_id.clone(),
            depth: prep.depth,
            status: SubagentRunStatus::Created,
        })
    }

    async fn launch_subagent_worker_unbounded(
        &self,
        spawned: &SpawnedSubagent,
        model_override: Option<String>,
        max_iterations: Option<u32>,
    ) {
        // Caller already holds the per-parent concurrency permit (`E2`).
        self.inner
            .runtime
            .spawn_subagent_worker(
                spawned.child_task_id.clone(),
                model_override,
                PlanningMode::Skip,
                Vec::new(),
                Vec::new(),
                max_iterations,
                Vec::new(),
            )
            .await;
    }

    async fn launch_subagent_worker_bounded(
        &self,
        spawned: &SpawnedSubagent,
        model_override: Option<String>,
        max_iterations: Option<u32>,
    ) {
        let svc = self.clone();
        let spawned_clone = spawned.clone();
        let parent_sem = self.parent_semaphore_for(&spawned.parent_task_id).await;
        let parent_cancel = self.parent_cancel_token(&spawned.parent_task_id).await;
        tokio::spawn(async move {
            let permit = tokio::select! {
                biased;
                _ = parent_cancel.cancelled() => {
                    let _ = svc
                        .inner
                        .runtime
                        .cancel_task(&spawned_clone.child_task_id, &spawned_clone.root_correlation_id)
                        .await;
                    return;
                }
                res = parent_sem.acquire_owned() => match res {
                    Ok(p) => p,
                    Err(_) => return,
                },
            };
            svc.inner
                .runtime
                .run_subagent_inline(
                    spawned_clone.child_task_id,
                    model_override,
                    PlanningMode::Skip,
                    Vec::new(),
                    Vec::new(),
                    max_iterations,
                    Vec::new(),
                )
                .await;
            drop(permit);
        });
    }

    async fn await_subagent_run(
        &self,
        run_id: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<SubagentRunRecord> {
        let mut rx = self.inner.runtime.events().subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));

        loop {
            if let Some(run) = self.get_subagent_run(run_id).await?
                && run.status.is_terminal()
            {
                return Ok(run);
            }

            let now = tokio::time::Instant::now();
            if now >= deadline {
                if let Some(run) = self.get_subagent_run(run_id).await?
                    && !run.status.is_terminal()
                {
                    let _ = self
                        .inner
                        .runtime
                        .fail_task_external(
                            &run.child_task_id,
                            "SUBAGENT_TIMEOUT",
                            &format!("subagent run '{run_id}' exceeded timeout ({timeout_secs}s)"),
                            &run.root_correlation_id,
                        )
                        .await;
                    if let Some(updated) = self.get_subagent_run(run_id).await? {
                        return Ok(updated);
                    }
                }
                return Err(CraftoriaError::ProviderTimeout(format!(
                    "subagent run '{run_id}' timed out"
                )));
            }

            let poll_step = Duration::from_millis(100).min(deadline - now);
            tokio::select! {
                _ = cancel.cancelled() => {
                    if let Some(run) = self.get_subagent_run(run_id).await?
                        && !run.status.is_terminal()
                    {
                        let _ = self
                            .inner
                            .runtime
                            .cancel_task(&run.child_task_id, &run.root_correlation_id)
                            .await;
                    }
                    return self
                        .get_subagent_run(run_id)
                        .await?
                        .ok_or_else(|| CraftoriaError::not_found("SUBAGENT_RUN_NOT_FOUND", "run disappeared"));
                }
                ev = tokio::time::timeout(poll_step, rx.recv()) => {
                    if let Ok(Ok(env)) = ev
                        && env.aggregate_id == run_id
                        && matches!(
                            env.event_type.as_str(),
                            "subagent.completed" | "subagent.failed" | "subagent.status_changed"
                        )
                        && let Some(run) = self.get_subagent_run(run_id).await?
                        && run.status.is_terminal()
                    {
                        return Ok(run);
                    }
                }
            }
        }
    }

    async fn load_subagent_children(
        &self,
        parent_task_id: &str,
        recursive: bool,
        guard_depth: u32,
    ) -> Result<Vec<SubagentRunRecord>> {
        if guard_depth > 16 {
            return Ok(Vec::new());
        }

        let rows = sqlx::query(
            r#"
            SELECT id, parent_task_id, child_task_id, parent_agent_id, child_agent_id,
                   role_id, permission_profile_id, root_correlation_id, depth, brief,
                   status, result_summary, created_at, completed_at
            FROM subagent_runs
            WHERE parent_task_id = ?
            ORDER BY created_at ASC, id ASC
            "#,
        )
        .bind(parent_task_id)
        .fetch_all(self.inner.runtime.tasks().db().read_pool())
        .await?;

        let mut runs = Vec::with_capacity(rows.len());
        for row in rows {
            let mut rec = self.hydrate_subagent_row(row).await?;
            if recursive {
                rec.children = Box::pin(self.load_subagent_children(
                    &rec.child_task_id,
                    true,
                    guard_depth + 1,
                ))
                .await?;
            }
            runs.push(rec);
        }
        Ok(runs)
    }

    async fn hydrate_subagent_row(&self, r: sqlx::sqlite::SqliteRow) -> Result<SubagentRunRecord> {
        let child_task_id: String = r.get("child_task_id");
        let run_id: String = r.get("id");
        let status_str: String = r.get("status");
        let db = self.inner.runtime.tasks().db();

        let (in_tok, out_tok, cost): (i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT COALESCE(SUM(input_tokens), 0),
                   COALESCE(SUM(output_tokens), 0),
                   COALESCE(SUM(estimated_cost_micro_usd), 0)
            FROM usage_records
            WHERE task_id = ?
            "#,
        )
        .bind(&child_task_id)
        .fetch_one(db.read_pool())
        .await?;

        let untrusted_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM agent_messages WHERE subagent_run_id = ? AND is_untrusted = 1",
        )
        .bind(&run_id)
        .fetch_one(db.read_pool())
        .await?;

        Ok(SubagentRunRecord {
            id: run_id,
            parent_task_id: r.get("parent_task_id"),
            child_task_id,
            parent_agent_id: r.get("parent_agent_id"),
            child_agent_id: r.get("child_agent_id"),
            role_id: r.get("role_id"),
            permission_profile_id: r.get("permission_profile_id"),
            root_correlation_id: r.get("root_correlation_id"),
            depth: r.get::<i64, _>("depth") as u32,
            brief: r.get("brief"),
            status: SubagentRunStatus::from_db(&status_str).unwrap_or(SubagentRunStatus::Failed),
            result_summary: r.get("result_summary"),
            created_at: r.get("created_at"),
            completed_at: r.get("completed_at"),
            input_tokens: in_tok,
            output_tokens: out_tok,
            estimated_cost_micro_usd: cost,
            is_untrusted: untrusted_count.0 > 0,
            children: Vec::new(),
        })
    }

    async fn workspace_lock_for(&self, workspace_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self.inner.workspace_write_locks.lock().await;
        if guard.len() > 256 {
            guard.retain(|_, v| Arc::strong_count(v) > 1);
        }
        guard
            .entry(workspace_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn parent_semaphore_for(&self, parent_task_id: &str) -> Arc<Semaphore> {
        let limit = self
            .inner
            .runtime
            .runtime_cfg()
            .max_concurrent_subagents
            .max(1);
        let mut guard = self.inner.parent_semaphores.lock().await;
        if guard.len() > 256 {
            guard.retain(|_, v| Arc::strong_count(v) > 1);
        }
        guard
            .entry(parent_task_id.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(limit)))
            .clone()
    }

    async fn collect_task_file_scope_layers(
        &self,
        task_id: &str,
        agent: &crate::agent::domain::AgentRecord,
    ) -> Result<Vec<Vec<String>>> {
        let mut layers = Vec::new();
        if let Some(arr) = agent
            .config_json
            .get("file_scope")
            .and_then(|v| v.as_array())
        {
            let items: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if !items.is_empty() {
                layers.push(items);
            }
        }
        let mut cur_parent = self
            .inner
            .runtime
            .tasks()
            .get_task(task_id)
            .await?
            .and_then(|t| t.parent_task_id);
        let mut hops = 0usize;
        while let Some(pid) = cur_parent {
            hops += 1;
            if hops > 16 {
                break;
            }
            let Some(pt) = self.inner.runtime.tasks().get_task(&pid).await? else {
                break;
            };
            if let Some(pa) = self.inner.runtime.agents().get_agent(&pt.agent_id).await?
                && let Some(arr) = pa.config_json.get("file_scope").and_then(|v| v.as_array())
            {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|v| v.as_str().map(str::trim))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                if !items.is_empty() {
                    layers.push(items);
                }
            }
            cur_parent = pt.parent_task_id;
        }
        Ok(layers)
    }

    async fn resolve_strictest_persisted_profile_id(
        &self,
        parent_task_id: &str,
        parent_agent: &crate::agent::domain::AgentRecord,
    ) -> Result<String> {
        let mut best_id = parent_agent.permission_profile_id.clone();
        let Some(mut best_prof) = self
            .inner
            .runtime
            .permissions()
            .load_profile(&best_id)
            .await?
        else {
            return Err(CraftoriaError::forbidden(
                "PERMISSION_ESCALATION_DENIED",
                "parent permission profile is missing or invalid (fail-closed)",
            ));
        };

        let mut cur_parent = self
            .inner
            .runtime
            .tasks()
            .get_task(parent_task_id)
            .await?
            .and_then(|t| t.parent_task_id);
        let mut hops = 0usize;
        while let Some(pid) = cur_parent {
            hops += 1;
            if hops > 16 {
                break;
            }
            let Some(pt) = self.inner.runtime.tasks().get_task(&pid).await? else {
                break;
            };
            let Some(pa) = self.inner.runtime.agents().get_agent(&pt.agent_id).await? else {
                break;
            };
            let Some(ap) = self
                .inner
                .runtime
                .permissions()
                .load_profile(&pa.permission_profile_id)
                .await?
            else {
                return Err(CraftoriaError::forbidden(
                    "PERMISSION_ESCALATION_DENIED",
                    "ancestor permission profile is missing or invalid (fail-closed)",
                ));
            };
            if risk_policy_permissiveness_rank(ap.default_risk_policy)
                < risk_policy_permissiveness_rank(best_prof.default_risk_policy)
                || (ap.default_risk_policy == best_prof.default_risk_policy
                    && ap.rules.allow.len() < best_prof.rules.allow.len())
            {
                best_id = ap.id.clone();
                best_prof = ap;
            }
            cur_parent = pt.parent_task_id;
        }
        Ok(best_id)
    }
}

struct PreparedDelegation {
    parent_task_id: String,
    parent_agent_id: String,
    role_id: String,
    role_name: String,
    brief: String,
    effective_workspace_id: Option<String>,
    chosen_profile_id: String,
    effective_model_id: Option<String>,
    max_iterations: Option<u32>,
    root_correlation_id: String,
    depth: u32,
    explicit_read_only: bool,
    is_read_only: bool,
    file_scope: Vec<String>,
}

fn compute_workspace_lock_flags(items: &[PreparedDelegation]) -> Vec<bool> {
    let mut flags = vec![false; items.len()];
    for i in 0..items.len() {
        if items[i].is_read_only {
            continue;
        }
        let Some(ws_i) = items[i].effective_workspace_id.as_deref() else {
            continue;
        };
        for j in 0..items.len() {
            if i == j || items[j].is_read_only {
                continue;
            }
            if items[j].effective_workspace_id.as_deref() != Some(ws_i) {
                continue;
            }
            if scopes_may_overlap(&items[i].file_scope, &items[j].file_scope) {
                flags[i] = true;
                break;
            }
        }
    }
    flags
}

fn scopes_may_overlap(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let set_a: HashSet<&str> = a.iter().map(|s| s.trim_matches('/')).collect();
    for sb in b.iter().map(|s| s.trim_matches('/')) {
        for sa in &set_a {
            if sa == &sb || sa.starts_with(&format!("{sb}/")) || sb.starts_with(&format!("{sa}/")) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prep_item(ws: Option<&str>, read_only: bool, file_scope: &[&str]) -> PreparedDelegation {
        PreparedDelegation {
            parent_task_id: "tsk_parent".into(),
            parent_agent_id: "ag_main".into(),
            role_id: "role_coder".into(),
            role_name: "Developer".into(),
            brief: "work".into(),
            effective_workspace_id: ws.map(str::to_string),
            chosen_profile_id: "prof_standard".into(),
            effective_model_id: None,
            max_iterations: None,
            root_correlation_id: "cor_root".into(),
            depth: 1,
            explicit_read_only: read_only,
            is_read_only: read_only,
            file_scope: file_scope.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    #[test]
    fn unit_scopes_may_overlap_handles_empty_exact_nested_and_disjoint() {
        assert!(scopes_may_overlap(&[], &["src/a.rs".into()]));
        assert!(scopes_may_overlap(&["src/a.rs".into()], &[]));
        assert!(scopes_may_overlap(
            &["src/a.rs".into()],
            &["src/a.rs".into()]
        ));
        assert!(scopes_may_overlap(&["src/".into()], &["src/a.rs".into()]));
        assert!(scopes_may_overlap(&["src/a.rs".into()], &["src".into()]));
        assert!(!scopes_may_overlap(
            &["src/a.rs".into()],
            &["src/b.rs".into()]
        ));
        assert!(!scopes_may_overlap(
            &["src_extra/a.rs".into()],
            &["src/a.rs".into()]
        ));
    }

    #[test]
    fn unit_compute_workspace_lock_flags_only_serializes_overlapping_mutators() {
        // Read-only branches on the same workspace run concurrently.
        let ro = vec![
            prep_item(Some("ws_1"), true, &[]),
            prep_item(Some("ws_1"), true, &[]),
        ];
        assert_eq!(compute_workspace_lock_flags(&ro), vec![false, false]);

        // Mutating branches on different workspaces run concurrently.
        let diff_ws = vec![
            prep_item(Some("ws_1"), false, &[]),
            prep_item(Some("ws_2"), false, &[]),
        ];
        assert_eq!(compute_workspace_lock_flags(&diff_ws), vec![false, false]);

        // Mutating branches on same workspace with disjoint file scopes run concurrently.
        let disjoint = vec![
            prep_item(Some("ws_1"), false, &["src/a.rs"]),
            prep_item(Some("ws_1"), false, &["src/b.rs"]),
        ];
        assert_eq!(compute_workspace_lock_flags(&disjoint), vec![false, false]);

        // Overlapping mutating branches serialize, while third read-only branch stays concurrent.
        let mixed = vec![
            prep_item(Some("ws_1"), false, &["src/a.rs"]),
            prep_item(Some("ws_1"), false, &["src/"]),
            prep_item(Some("ws_1"), true, &[]),
        ];
        assert_eq!(
            compute_workspace_lock_flags(&mixed),
            vec![true, true, false]
        );
    }
}
