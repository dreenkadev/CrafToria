use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::{RwLock, Semaphore, broadcast};
use tracing::{error, info, warn};

use crate::agent::WorkflowService;
use crate::agent::runtime::task_repo::CreateTaskRowInput;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode, SubmitTaskInput, TaskOrigin};
use crate::automation::models::{
    CreateEventHookInput, EventHookRecord, HookActionType, HookExecutionRecord,
    UpdateEventHookInput, ensure_json_object,
};
use crate::automation::repository::AutomationRepository;
use crate::automation::scheduler::{extract_entry_step_id, extract_entry_workflow_step, hash_json};
use crate::core::config::AutomationConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};

/// Internal Event Hook service & EventBus reactive dispatcher (`F4`) with loop-depth guard (`max_depth`).
#[derive(Clone)]
pub struct EventHookService {
    repo: AutomationRepository,
    runtime: AgentRuntimeEngine,
    audit: AuditLogger,
    events: EventBus,
    config: AutomationConfig,
    /// Maps `event_id -> hook_depth` with bounded FIFO eviction so multi-hop event chains
    /// cannot bypass `max_depth` even when intermediate events don't carry `hook_depth` in payload.
    causation_depths: Arc<RwLock<(HashMap<String, u32>, VecDeque<String>)>>,
    workflows: Option<WorkflowService>,
}

impl EventHookService {
    pub fn new(
        repo: AutomationRepository,
        runtime: AgentRuntimeEngine,
        audit: AuditLogger,
        events: EventBus,
        config: AutomationConfig,
    ) -> Self {
        Self {
            repo,
            runtime,
            audit,
            events,
            config,
            causation_depths: Arc::new(RwLock::new((HashMap::new(), VecDeque::new()))),
            workflows: None,
        }
    }

    pub fn with_workflows(mut self, workflows: WorkflowService) -> Self {
        self.workflows = Some(workflows);
        self
    }

    pub async fn create_hook(
        &self,
        input: CreateEventHookInput,
        idempotency_key: Option<&str>,
        _correlation_id: &str,
    ) -> Result<EventHookRecord> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CraftoriaError::validation_field(
                "INVALID_HOOK_NAME",
                "name",
                "hook name cannot be empty",
                "hook name cannot be empty",
            ));
        }
        let event_type = input.event_type.trim().to_string();
        if event_type.is_empty() {
            return Err(CraftoriaError::validation_field(
                "INVALID_EVENT_TYPE",
                "event_type",
                "event_type cannot be empty",
                "event_type cannot be empty",
            ));
        }
        ensure_json_object(&input.filter_json, "filter_json")?;

        let max_depth = input
            .max_depth
            .unwrap_or(self.config.default_hook_max_depth);
        if max_depth == 0 {
            return Err(CraftoriaError::validation_field(
                "INVALID_MAX_DEPTH",
                "max_depth",
                "max_depth must be >= 1",
                "max_depth must be >= 1",
            ));
        }

        if input.target_id.trim().is_empty() {
            return Err(CraftoriaError::validation_field(
                "INVALID_TARGET_ID",
                "target_id",
                "target_id cannot be empty",
                "target_id cannot be empty",
            ));
        }

        match input.action_type {
            HookActionType::AgentTask => self.repo.verify_agent_exists(&input.target_id).await?,
            HookActionType::Workflow => {
                let _ = self.repo.verify_workflow_enabled(&input.target_id).await?;
            }
            HookActionType::Notification => {}
        }

        let req_hash = hash_json(&serde_json::json!({
            "name": name,
            "event_type": event_type,
            "filter_json": input.filter_json,
            "action_type": input.action_type,
            "target_id": input.target_id,
            "max_depth": max_depth,
            "enabled": input.enabled,
        }));
        if let Some(key) = idempotency_key
            && let Some((_, cached)) = self.repo.check_idempotency("hooks", key, &req_hash).await?
            && let Ok(hook) = serde_json::from_value::<EventHookRecord>(cached["data"].clone())
        {
            return Ok(hook);
        }

        let hook = EventHookRecord {
            id: format!("hk_{}", new_id()),
            name,
            event_type,
            filter_json: input.filter_json,
            action_type: input.action_type,
            target_id: input.target_id,
            max_depth,
            enabled: input.enabled,
            created_at: now_utc_iso(),
        };

        let mut tx = self.repo.db().begin_write().await?;
        self.repo.insert_hook_in_tx(&mut tx, &hook).await?;
        if let Some(key) = idempotency_key {
            let cached = serde_json::json!({ "data": hook });
            self.repo
                .store_idempotency_in_tx(&mut tx, "hooks", key, &req_hash, 201, &cached)
                .await?;
        }
        tx.commit().await?;
        Ok(hook)
    }

    pub async fn list_hooks(&self, event_type: Option<&str>) -> Result<Vec<EventHookRecord>> {
        self.repo.list_hooks(event_type).await
    }

    pub async fn get_hook(&self, hook_id: &str) -> Result<Option<EventHookRecord>> {
        self.repo.get_hook(hook_id).await
    }

    pub async fn update_hook(
        &self,
        hook_id: &str,
        input: UpdateEventHookInput,
    ) -> Result<EventHookRecord> {
        let mut hook = self.repo.get_hook(hook_id).await?.ok_or_else(|| {
            CraftoriaError::not_found(
                "HOOK_NOT_FOUND",
                format!("event hook '{hook_id}' not found"),
            )
        })?;
        if let Some(ev_type) = input.event_type {
            let t = ev_type.trim().to_string();
            if t.is_empty() {
                return Err(CraftoriaError::validation_field(
                    "INVALID_EVENT_TYPE",
                    "event_type",
                    "event_type cannot be empty",
                    "event_type cannot be empty",
                ));
            }
            hook.event_type = t;
        }
        if let Some(filter) = input.filter_json {
            ensure_json_object(&filter, "filter_json")?;
            hook.filter_json = filter;
        }
        if let Some(max_depth) = input.max_depth {
            if max_depth == 0 {
                return Err(CraftoriaError::validation_field(
                    "INVALID_MAX_DEPTH",
                    "max_depth",
                    "max_depth must be >= 1",
                    "max_depth must be >= 1",
                ));
            }
            hook.max_depth = max_depth;
        }
        if let Some(enabled) = input.enabled {
            hook.enabled = enabled;
        }
        self.repo.update_hook(&hook).await?;
        Ok(hook)
    }

    pub async fn delete_hook(&self, hook_id: &str) -> Result<()> {
        self.repo.delete_hook(hook_id).await
    }

    pub async fn list_executions(&self, hook_id: Option<&str>) -> Result<Vec<HookExecutionRecord>> {
        self.repo.list_hook_executions(hook_id).await
    }

    /// Evaluate a single `EventEnvelope` against all enabled matching hooks (`F4`).
    pub async fn process_event(&self, envelope: &EventEnvelope) -> Result<usize> {
        // Never allow internal guard alerts to trigger hooks recursively.
        if envelope.event_type == "hook.recursion_halted" {
            return Ok(0);
        }

        let current_depth = self.resolve_event_depth(envelope).await;
        {
            let mut guard = self.causation_depths.write().await;
            let (map, order) = &mut *guard;
            if !map.contains_key(&envelope.event_id) {
                while map.len() >= 4096 {
                    if let Some(oldest) = order.pop_front() {
                        map.remove(&oldest);
                    } else {
                        break;
                    }
                }
                order.push_back(envelope.event_id.clone());
            }
            map.insert(envelope.event_id.clone(), current_depth);
        }

        let hooks = self
            .repo
            .list_enabled_hooks_for_event(&envelope.event_type)
            .await?;
        if hooks.is_empty() {
            return Ok(0);
        }

        let mut triggered = 0usize;
        for hook in hooks {
            if !matches_filter(&hook.filter_json, envelope) {
                continue;
            }

            let next_depth = current_depth.saturating_add(1);
            let exec_id = format!("hkx_{}", new_id());

            if next_depth > hook.max_depth {
                let err_msg = format!(
                    "hook '{}' ({}) halted at recursion depth {} (max_depth={})",
                    hook.name, hook.id, next_depth, hook.max_depth
                );
                let mut tx = self.repo.db().begin_write().await?;
                let claimed = self
                    .repo
                    .try_claim_hook_execution_in_tx(
                        &mut tx,
                        &HookExecutionRecord {
                            id: exec_id.clone(),
                            hook_id: hook.id.clone(),
                            trigger_event_id: envelope.event_id.clone(),
                            causation_id: envelope.causation_id.clone(),
                            depth: next_depth,
                            status: "halted_max_depth".to_string(),
                            target_task_id: None,
                            target_workflow_run_id: None,
                            error_text: Some(err_msg.clone()),
                            created_at: now_utc_iso(),
                        },
                    )
                    .await?;
                if claimed {
                    self.audit
                        .record_in_tx(
                            &mut tx,
                            AuditEntry {
                                actor_type: "system".to_string(),
                                actor_id: Some(hook.id.clone()),
                                action: "hook.recursion_halted".to_string(),
                                target_resource: format!("event_hook:{}", hook.id),
                                outcome: "deny".to_string(),
                                metadata: serde_json::json!({
                                    "hook_id": hook.id,
                                    "trigger_event_id": envelope.event_id,
                                    "event_type": envelope.event_type,
                                    "depth": next_depth,
                                    "max_depth": hook.max_depth,
                                }),
                                correlation_id: Some(envelope.correlation_id.clone()),
                            },
                        )
                        .await?;
                }
                tx.commit().await?;

                if claimed {
                    error!(
                        hook_id = %hook.id,
                        event_id = %envelope.event_id,
                        depth = next_depth,
                        max_depth = hook.max_depth,
                        "F4 recursion guard halted event hook loop"
                    );
                    self.events.publish(EventEnvelope::new(
                        "hook.recursion_halted",
                        "hooks",
                        SourceDomain::Security,
                        hook.id.clone(),
                        envelope.correlation_id.clone(),
                        Some(envelope.event_id.clone()),
                        serde_json::json!({
                            "hook_id": hook.id,
                            "trigger_event_id": envelope.event_id,
                            "depth": next_depth,
                            "max_depth": hook.max_depth,
                        }),
                    ));
                }
                continue;
            }

            // Atomically claim (hook_id, trigger_event_id) so duplicate event delivery fires at most once.
            {
                let mut tx = self.repo.db().begin_write().await?;
                let claimed = self
                    .repo
                    .try_claim_hook_execution_in_tx(
                        &mut tx,
                        &HookExecutionRecord {
                            id: exec_id.clone(),
                            hook_id: hook.id.clone(),
                            trigger_event_id: envelope.event_id.clone(),
                            causation_id: envelope.causation_id.clone(),
                            depth: next_depth,
                            status: "triggered".to_string(),
                            target_task_id: None,
                            target_workflow_run_id: None,
                            error_text: None,
                            created_at: now_utc_iso(),
                        },
                    )
                    .await?;
                tx.commit().await?;
                if !claimed {
                    continue;
                }
            }

            match self.dispatch_hook_action(&hook, envelope, next_depth).await {
                Ok((task_id, wfr_id)) => {
                    let _ = self
                        .repo
                        .update_hook_execution_result(
                            &exec_id,
                            "triggered",
                            task_id.as_deref(),
                            wfr_id.as_deref(),
                            None,
                        )
                        .await;
                    triggered += 1;
                    info!(
                        hook_id = %hook.id,
                        event_type = %envelope.event_type,
                        depth = next_depth,
                        "F4 event hook dispatched"
                    );
                }
                Err(err) => {
                    let msg = err.client_message();
                    let _ = self
                        .repo
                        .update_hook_execution_result(&exec_id, "failed", None, None, Some(&msg))
                        .await;
                    warn!(hook_id = %hook.id, error = %err, "event hook target dispatch failed");
                }
            }
        }

        Ok(triggered)
    }

    async fn resolve_event_depth(&self, envelope: &EventEnvelope) -> u32 {
        let payload_depth = envelope
            .payload
            .get("hook_depth")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;

        let mut causation_depth = 0u32;
        if let Some(ref cid) = envelope.causation_id {
            if let Some(d) = self.causation_depths.read().await.0.get(cid).copied() {
                causation_depth = d;
            } else if let Ok(Some((d,))) = sqlx::query_as::<_, (i64,)>(
                "SELECT depth FROM hook_executions WHERE trigger_event_id = ? ORDER BY depth DESC LIMIT 1",
            )
            .bind(cid)
            .fetch_optional(self.repo.db().read_pool())
            .await
            {
                causation_depth = d.max(0) as u32;
            }
        }

        payload_depth.max(causation_depth)
    }

    async fn dispatch_hook_action(
        &self,
        hook: &EventHookRecord,
        envelope: &EventEnvelope,
        next_depth: u32,
    ) -> Result<(Option<String>, Option<String>)> {
        match hook.action_type {
            HookActionType::AgentTask => {
                let prompt = hook
                    .filter_json
                    .get("_action_prompt")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!(
                            "Event hook '{}' triggered by '{}' ({})",
                            hook.name, envelope.event_type, envelope.aggregate_id
                        )
                    });
                let agent_workspace_id: Option<String> =
                    sqlx::query_scalar("SELECT workspace_id FROM agents WHERE id = ?")
                        .bind(&hook.target_id)
                        .fetch_optional(self.repo.db().read_pool())
                        .await
                        .ok()
                        .flatten()
                        .flatten();
                let task = self
                    .runtime
                    .submit_task_with_origin(
                        SubmitTaskInput {
                            agent_id: hook.target_id.clone(),
                            session_id: None,
                            workspace_id: agent_workspace_id,
                            goal_id: None,
                            prompt,
                            file_refs: Vec::new(),
                            attachments: Vec::new(),
                            explicit_model_id: None,
                            planning_mode: PlanningMode::Skip,
                            initial_plan: None,
                            max_iterations: Some(5),
                            correlation_id: envelope.correlation_id.clone(),
                            is_subagent: false,
                        },
                        TaskOrigin {
                            scheduled_job_id: None,
                            workflow_run_id: None,
                            causation_id: Some(envelope.event_id.clone()),
                            hook_depth: next_depth,
                            batch_id: None,
                        },
                    )
                    .await?;
                Ok((Some(task.id), None))
            }
            HookActionType::Workflow => {
                let def = self.repo.verify_workflow_enabled(&hook.target_id).await?;
                let mut tx = self.repo.db().begin_write().await?;
                let (wfr_id, wf_evt) = self
                    .repo
                    .create_workflow_run_in_tx(
                        &mut tx,
                        &hook.target_id,
                        "event_hook",
                        &serde_json::json!({
                            "trigger_event_id": envelope.event_id,
                            "event_type": envelope.event_type,
                            "hook_depth": next_depth,
                        }),
                        &envelope.correlation_id,
                        Some(&envelope.event_id),
                    )
                    .await?;

                let payload_ctx = serde_json::json!({
                    "prompt": format!(
                        "Workflow triggered by event hook '{}' on '{}'",
                        hook.name, envelope.event_type
                    )
                });
                let step = extract_entry_workflow_step(&def, &payload_ctx);
                let mut spawned_tid = None;
                let mut task_evt_opt = None;
                if let Some((agent_id, prompt)) = step {
                    let (task, task_evt) = self
                        .runtime
                        .tasks()
                        .create_task_in_tx(
                            &mut tx,
                            CreateTaskRowInput {
                                session_id: None,
                                agent_id,
                                workspace_id: None,
                                goal_id: None,
                                parent_task_id: None,
                                correlation_id: envelope.correlation_id.clone(),
                                prompt,
                                initial_plan: None,
                            },
                            TaskOrigin {
                                scheduled_job_id: None,
                                workflow_run_id: Some(wfr_id.clone()),
                                causation_id: Some(envelope.event_id.clone()),
                                hook_depth: next_depth,
                                batch_id: None,
                            },
                        )
                        .await?;
                    spawned_tid = Some(task.id);
                    task_evt_opt = Some(task_evt);
                }
                tx.commit().await?;

                self.events.publish(wf_evt);
                if let Some(te) = task_evt_opt {
                    self.events.publish(te);
                }
                if let Some(ref tid) = spawned_tid {
                    self.runtime
                        .spawn_existing_task(
                            tid.clone(),
                            None,
                            PlanningMode::Skip,
                            Vec::new(),
                            Some(5),
                        )
                        .await;
                }
                if let Some(ref wf_svc) = self.workflows {
                    let entry_pair = spawned_tid
                        .clone()
                        .and_then(|tid| extract_entry_step_id(&def).map(|sid| (sid, tid)));
                    let _ = wf_svc
                        .spawn_existing_run_driver(
                            wfr_id.clone(),
                            def,
                            payload_ctx,
                            entry_pair,
                            envelope.correlation_id.clone(),
                        )
                        .await;
                }
                Ok((spawned_tid, Some(wfr_id)))
            }
            HookActionType::Notification => {
                let category = if hook.target_id.trim().is_empty() {
                    "system"
                } else {
                    hook.target_id.as_str()
                };
                let severity = if envelope.event_type.ends_with(".failed") {
                    "error"
                } else {
                    "info"
                };
                let title = format!("Hook: {}", hook.name);
                let body = format!(
                    "Event '{}' on '{}' (correlation_id={})",
                    envelope.event_type, envelope.aggregate_id, envelope.correlation_id
                );

                let mut tx = self.repo.db().begin_write().await?;
                let notif_evt = self
                    .repo
                    .insert_notification_in_tx(
                        &mut tx,
                        crate::automation::repository::InsertNotificationInput {
                            category,
                            severity,
                            title: &title,
                            body: &body,
                            target_ref: Some(&envelope.aggregate_id),
                            correlation_id: &envelope.correlation_id,
                            causation_id: Some(&envelope.event_id),
                            hook_depth: next_depth,
                        },
                    )
                    .await?;
                tx.commit().await?;
                self.events.publish(notif_evt);
                Ok((None, None))
            }
        }
    }
}

/// Spawn the asynchronous EventBus hook dispatcher loop (never blocks event producers, `F4`).
pub fn spawn_hook_listener(
    service: EventHookService,
    mut rx: broadcast::Receiver<EventEnvelope>,
    shutdown: tokio_util::sync::CancellationToken,
) {
    tokio::spawn(async move {
        let concurrency = Arc::new(Semaphore::new(32));
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                msg = rx.recv() => {
                    match msg {
                        Ok(envelope) => {
                            let svc = service.clone();
                            let sem = concurrency.clone();
                            tokio::spawn(async move {
                                let Ok(_permit) = sem.acquire_owned().await else {
                                    return;
                                };
                                if let Err(err) = svc.process_event(&envelope).await {
                                    warn!(
                                        event_type = %envelope.event_type,
                                        error = %err,
                                        "event hook processing error"
                                    );
                                }
                            });
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped = skipped, "event hook subscriber lagged");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
}

fn matches_filter(filter: &Value, envelope: &EventEnvelope) -> bool {
    let Some(obj) = filter.as_object() else {
        return true;
    };
    for (key, expected) in obj {
        // Internal action config keys starting with '_' are not event match predicates.
        if key.starts_with('_') {
            continue;
        }
        let actual = resolve_event_field(envelope, key);
        let Some(actual_val) = actual else {
            return false;
        };
        if let Some(arr) = expected.as_array() {
            if !arr.iter().any(|candidate| candidate == &actual_val) {
                return false;
            }
        } else if &actual_val != expected {
            return false;
        }
    }
    true
}

fn resolve_event_field(envelope: &EventEnvelope, key: &str) -> Option<Value> {
    match key {
        "aggregate_id" => return Some(Value::String(envelope.aggregate_id.clone())),
        "producer" => return Some(Value::String(envelope.producer.clone())),
        "source_domain" => return Some(Value::String(envelope.source_domain.as_str().to_string())),
        "correlation_id" => return Some(Value::String(envelope.correlation_id.clone())),
        _ => {}
    }

    let mut cur = &envelope.payload;
    for part in key.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur.clone())
}
