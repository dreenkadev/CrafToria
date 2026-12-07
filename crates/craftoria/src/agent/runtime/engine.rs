use std::sync::Arc;
use std::time::Instant;

use serde::Deserialize;
use sqlx::Row;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tracing::{Instrument, error, info, info_span, warn};

use crate::agent::context::{ContextAssemblyInput, ContextManager};
use crate::agent::domain::{
    AgentRecord, AgentRepository, AgentRoleRecord, ExecutionPlan, PlanStepStatus, TaskRecord,
};
use crate::agent::history::{AppendMessageInput, ConversationHistoryService};
use crate::agent::runtime::planner::PlannerService;
use crate::agent::runtime::steering::{ActiveTaskRegistry, SteerAction, SteeringSignal};
use crate::agent::runtime::streaming::StreamCoordinator;
use crate::agent::runtime::task_repo::{
    CreateTaskRowInput, TaskCheckpoint, TaskOrigin, TaskRepository,
};
use crate::agent::session::SessionService;
use crate::contracts::{FileReferenceSpec, WorkspacePort, parse_file_reference_spec};
use crate::core::config::RuntimeConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;
use crate::core::types::{AgentStatus, MessageRole, SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope, StreamFrame};
use crate::observability::{
    ErrorTracker, RecordErrorInput, RecordSpanInput, RecoveryAction, TraceService, TraceSpanKind,
    TraceSpanStatus, classify_error_code,
};
use crate::providers::{
    MediaAttachment, ModelFallbackExecutor, NormalizedChatRequest, ProviderMessage,
    RequiredCapabilities,
};
use crate::security::approvals::ApprovalService;
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::permissions::{
    PermissionEvaluator, PermissionProfileRecord, intersect_profiles, restrict_profile_to_tools,
};
use crate::security::redaction::SecretRedactor;
use crate::tools::{ToolContext, ToolControlSignal, ToolExecutor, ToolRegistry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanningMode {
    #[default]
    Auto,
    Required,
    Skip,
}

#[derive(Debug, Clone)]
pub struct SubmitTaskInput {
    pub agent_id: String,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub goal_id: Option<String>,
    pub prompt: String,
    pub file_refs: Vec<String>,
    pub attachments: Vec<MediaAttachment>,
    pub explicit_model_id: Option<String>,
    pub planning_mode: PlanningMode,
    pub initial_plan: Option<ExecutionPlan>,
    pub max_iterations: Option<u32>,
    pub correlation_id: String,
    pub is_subagent: bool,
}

#[derive(Debug, Clone)]
pub struct SubmitSessionMessageInput {
    pub session_id: String,
    pub content: String,
    pub file_refs: Vec<String>,
    pub attachments: Vec<MediaAttachment>,
    pub explicit_model_id: Option<String>,
    pub planning_mode: PlanningMode,
    pub correlation_id: String,
}

/// Core `A1` Autonomous Tool-Calling Loop & Task Execution Engine.
/// Runs asynchronously in Tokio independently of World View or WebSocket connections (`AC-A1-003`).
#[derive(Clone)]
pub struct AgentRuntimeEngine {
    agents: AgentRepository,
    sessions: SessionService,
    history: ConversationHistoryService,
    tasks: TaskRepository,
    planner: PlannerService,
    context: ContextManager,
    providers: ModelFallbackExecutor,
    tools_registry: ToolRegistry,
    tool_executor: ToolExecutor,
    permissions: PermissionEvaluator,
    approvals: ApprovalService,
    workspaces: Arc<dyn WorkspacePort>,
    steering: ActiveTaskRegistry,
    events: EventBus,
    redactor: SecretRedactor,
    runtime_cfg: RuntimeConfig,
    multimodal: Option<crate::multimodal::MultimodalService>,
    errors: Option<ErrorTracker>,
    traces: Option<TraceService>,
    self_learning: Option<crate::skills::SelfLearningEngine>,
    concurrency_sem: Arc<Semaphore>,
    subagent_sem: Arc<Semaphore>,
}

impl AgentRuntimeEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        agents: AgentRepository,
        sessions: SessionService,
        history: ConversationHistoryService,
        tasks: TaskRepository,
        planner: PlannerService,
        context: ContextManager,
        providers: ModelFallbackExecutor,
        tools_registry: ToolRegistry,
        tool_executor: ToolExecutor,
        permissions: PermissionEvaluator,
        approvals: ApprovalService,
        workspaces: Arc<dyn WorkspacePort>,
        steering: ActiveTaskRegistry,
        events: EventBus,
        redactor: SecretRedactor,
        runtime_cfg: RuntimeConfig,
    ) -> Self {
        let concurrency_sem = Arc::new(Semaphore::new(runtime_cfg.max_concurrent_tasks));
        let subagent_cap = runtime_cfg
            .max_concurrent_subagents
            .max(1)
            .saturating_mul(runtime_cfg.max_concurrent_tasks.max(1))
            .max(runtime_cfg.max_delegation_depth as usize + 1);
        let subagent_sem = Arc::new(Semaphore::new(subagent_cap));
        Self {
            agents,
            sessions,
            history,
            tasks,
            planner,
            context,
            providers,
            tools_registry,
            tool_executor,
            permissions,
            approvals,
            workspaces,
            steering,
            events,
            redactor,
            runtime_cfg,
            multimodal: None,
            errors: None,
            traces: None,
            self_learning: None,
            concurrency_sem,
            subagent_sem,
        }
    }

    pub fn with_multimodal(mut self, multimodal: crate::multimodal::MultimodalService) -> Self {
        self.multimodal = Some(multimodal);
        self
    }

    pub fn with_observability(mut self, errors: ErrorTracker, traces: TraceService) -> Self {
        self.errors = Some(errors);
        self.traces = Some(traces);
        self
    }

    pub fn with_self_learning(mut self, learning: crate::skills::SelfLearningEngine) -> Self {
        self.self_learning = Some(learning);
        self
    }

    pub fn tasks(&self) -> &TaskRepository {
        &self.tasks
    }

    pub fn steering(&self) -> &ActiveTaskRegistry {
        &self.steering
    }

    pub fn agents(&self) -> &AgentRepository {
        &self.agents
    }

    pub fn sessions(&self) -> &SessionService {
        &self.sessions
    }

    pub fn history(&self) -> &ConversationHistoryService {
        &self.history
    }

    pub fn permissions(&self) -> &PermissionEvaluator {
        &self.permissions
    }

    pub fn tools_registry(&self) -> &ToolRegistry {
        &self.tools_registry
    }

    pub fn tool_executor(&self) -> &ToolExecutor {
        &self.tool_executor
    }

    pub fn workspaces(&self) -> &Arc<dyn WorkspacePort> {
        &self.workspaces
    }

    pub fn events(&self) -> &EventBus {
        &self.events
    }

    pub fn redactor(&self) -> &SecretRedactor {
        &self.redactor
    }

    pub fn runtime_cfg(&self) -> &RuntimeConfig {
        &self.runtime_cfg
    }

    /// Submit a standalone or session-backed task and execute it asynchronously in Tokio (`202 Accepted`).
    pub async fn submit_task(&self, input: SubmitTaskInput) -> Result<TaskRecord> {
        self.submit_task_with_origin(input, TaskOrigin::default())
            .await
    }

    /// Submit a task carrying automation/hook origin metadata (`F1`, `F4`, `F5`, `F6`).
    pub async fn submit_task_with_origin(
        &self,
        input: SubmitTaskInput,
        origin: TaskOrigin,
    ) -> Result<TaskRecord> {
        if input.prompt.trim().is_empty() && input.attachments.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_PROMPT",
                "task prompt cannot be empty",
            ));
        }

        let agent = self
            .agents
            .get_agent(&input.agent_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::validation(
                    "AGENT_NOT_FOUND",
                    format!("agent '{}' does not exist", input.agent_id),
                )
            })?;

        if !agent.enabled || agent.status == AgentStatus::Disabled {
            return Err(CraftoriaError::validation(
                "AGENT_DISABLED",
                format!("agent '{}' is disabled", input.agent_id),
            ));
        }

        let session_ws = if let Some(sid) = &input.session_id {
            let sess = self.sessions.get(sid).await?;
            sess.workspace_id
        } else {
            None
        };

        let effective_ws_id = input
            .workspace_id
            .clone()
            .or(session_ws)
            .or_else(|| agent.workspace_id.clone());

        // Validate file_refs against workspace I6 boundary upfront (`API-CONTRACT` POST messages, `G6`).
        let mut parsed_file_refs: Vec<FileReferenceSpec> = Vec::new();
        if !input.file_refs.is_empty() {
            let ws_id = effective_ws_id.as_deref().ok_or_else(|| {
                CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    "file references require an assigned workspace",
                )
            })?;
            let ws_root = self
                .workspaces
                .get_workspace_root(ws_id)
                .await?
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "WORKSPACE_NOT_FOUND",
                        format!("workspace '{ws_id}' not found"),
                    )
                })?;
            for raw_ref in &input.file_refs {
                let spec = parse_file_reference_spec(raw_ref)?;
                let safe = canonicalize_in_workspace(&ws_root, &spec.path, false)?;
                if safe.is_dir() {
                    return Err(CraftoriaError::validation(
                        "PATH_IS_DIRECTORY",
                        format!("file reference '{}' is a directory", spec.path),
                    ));
                }
                parsed_file_refs.push(spec);
            }
        }

        let task = self
            .tasks
            .create_task_with_origin(
                CreateTaskRowInput {
                    session_id: input.session_id.clone(),
                    agent_id: input.agent_id.clone(),
                    workspace_id: effective_ws_id.clone(),
                    goal_id: input.goal_id.clone(),
                    parent_task_id: None,
                    correlation_id: input.correlation_id.clone(),
                    prompt: input.prompt.clone(),
                    initial_plan: input.initial_plan.clone(),
                },
                origin,
            )
            .await?;

        if !parsed_file_refs.is_empty() {
            let _ = self
                .tasks
                .append_event(
                    &task.id,
                    "task.file_references_attached",
                    serde_json::json!({ "file_refs": parsed_file_refs }),
                    &input.correlation_id,
                )
                .await;
        }

        self.spawn_worker(
            task.id.clone(),
            input.explicit_model_id,
            input.planning_mode,
            input.file_refs,
            input.attachments,
            input.max_iterations,
            input.is_subagent,
            Vec::new(),
        )
        .await;

        Ok(task)
    }

    /// Launch an already-persisted `TaskRecord` (e.g., created atomically by `SchedulerService`, `F7`).
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_existing_task(
        &self,
        task_id: String,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        max_iterations: Option<u32>,
    ) {
        self.spawn_worker(
            task_id,
            explicit_model_id,
            planning_mode,
            file_refs,
            Vec::new(),
            max_iterations,
            false,
            Vec::new(),
        )
        .await;
    }

    /// Submit a chat message to a session: persists `messages` (`A10`) and launches an `A1` task.
    pub async fn submit_session_message(
        &self,
        input: SubmitSessionMessageInput,
    ) -> Result<(String, TaskRecord)> {
        self.submit_session_message_with_multimodal(input, None, None, None)
            .await
    }

    pub async fn submit_session_message_with_multimodal(
        &self,
        input: SubmitSessionMessageInput,
        task_prompt_override: Option<String>,
        media_meta: Option<Vec<serde_json::Value>>,
        user_metadata: Option<serde_json::Value>,
    ) -> Result<(String, TaskRecord)> {
        let SubmitSessionMessageInput {
            session_id,
            content,
            file_refs,
            attachments,
            explicit_model_id,
            planning_mode,
            correlation_id,
        } = input;
        let session = self.sessions.get(&session_id).await?;

        // Validate file refs before persisting message/task (`G6`, `I6`).
        let mut parsed_file_refs: Vec<FileReferenceSpec> = Vec::new();
        if !file_refs.is_empty() {
            let ws_id = session.workspace_id.as_deref().ok_or_else(|| {
                CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    "file references require a session workspace",
                )
            })?;
            let ws_root = self
                .workspaces
                .get_workspace_root(ws_id)
                .await?
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "WORKSPACE_NOT_FOUND",
                        format!("workspace '{ws_id}' not found"),
                    )
                })?;
            for raw_ref in &file_refs {
                let spec = parse_file_reference_spec(raw_ref)?;
                let safe = canonicalize_in_workspace(&ws_root, &spec.path, false)?;
                if safe.is_dir() {
                    return Err(CraftoriaError::validation(
                        "PATH_IS_DIRECTORY",
                        format!("file reference '{}' is a directory", spec.path),
                    ));
                }
                parsed_file_refs.push(spec);
            }
        }

        let has_prompt_override = task_prompt_override.is_some();
        let effective_prompt = task_prompt_override.unwrap_or_else(|| content.clone());
        if content.trim().is_empty()
            && effective_prompt.trim().is_empty()
            && attachments.is_empty()
            && file_refs.is_empty()
            && media_meta.as_ref().is_none_or(|m| m.is_empty())
        {
            return Err(CraftoriaError::validation(
                "EMPTY_MESSAGE",
                "message content or attachments cannot be empty",
            ));
        }

        let att_json = if let Some(meta) = media_meta {
            if meta.is_empty() && file_refs.is_empty() {
                None
            } else {
                Some(serde_json::json!({
                    "file_refs": file_refs,
                    "file_refs_meta": parsed_file_refs,
                    "media": meta,
                }))
            }
        } else if attachments.is_empty() && file_refs.is_empty() {
            None
        } else {
            // Avoid persisting multi-megabyte inline base64 blobs inside `messages.attachments_json` (`DATABASE-SCHEMA` §1345).
            let compact_media: Vec<serde_json::Value> = attachments
                .iter()
                .map(|a| {
                    let preview = if a.data_or_url.len() > 512 {
                        format!("<inline_media:{} bytes>", a.data_or_url.len())
                    } else {
                        a.data_or_url.clone()
                    };
                    serde_json::json!({
                        "attachment_type": a.attachment_type,
                        "mime_type": a.mime_type,
                        "data_or_url": preview,
                    })
                })
                .collect();
            Some(serde_json::json!({
                "file_refs": file_refs,
                "file_refs_meta": parsed_file_refs,
                "media": compact_media,
            }))
        };

        if !has_prompt_override
            && attachments.is_empty()
            && file_refs.is_empty()
            && self
                .tasks
                .get_latest_session_task_by_statuses(&session_id, &[TaskStatus::WaitingForInput])
                .await?
                .is_some()
        {
            let task = self
                .steer_session(
                    &session_id,
                    SteerAction::Clarify,
                    Some(content),
                    &correlation_id,
                )
                .await?;
            let msg_id = self
                .history
                .list_uncompacted(&session_id, None)
                .await?
                .into_iter()
                .last()
                .map(|m| m.id)
                .unwrap_or_else(|| format!("msg_{}", new_id()));
            return Ok((msg_id, task));
        }

        let user_msg = self
            .history
            .append(AppendMessageInput {
                message_id: None,
                session_id: session_id.clone(),
                task_id: None,
                role: MessageRole::User,
                content: if content.trim().is_empty() {
                    effective_prompt.clone()
                } else {
                    content
                },
                attachments_json: att_json,
                metadata_json: user_metadata,
                correlation_id: correlation_id.clone(),
            })
            .await?;

        let task = self
            .submit_task(SubmitTaskInput {
                agent_id: session.agent_id,
                session_id: Some(session_id),
                workspace_id: session.workspace_id,
                goal_id: None,
                prompt: effective_prompt,
                file_refs,
                attachments,
                explicit_model_id,
                planning_mode,
                initial_plan: None,
                max_iterations: None,
                correlation_id,
                is_subagent: false,
            })
            .await?;

        Ok((user_msg.id, task))
    }

    pub async fn pause_task(&self, task_id: &str, correlation_id: &str) -> Result<TaskRecord> {
        let task = self
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        if task.status == TaskStatus::Paused {
            return Ok(task);
        }
        if task.status != TaskStatus::Running {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!("cannot pause task in state {}", task.status.as_str()),
            ));
        }

        if let Some(handle) = self.steering.get_by_task(task_id).await {
            let _ = handle.steer_tx.send(SteeringSignal::Pause).await;
            let descendants = self.collect_descendant_task_ids(task_id).await?;
            for desc_id in descendants {
                if let Some(sub_handle) = self.steering.get_by_task(&desc_id).await {
                    let _ = sub_handle.steer_tx.send(SteeringSignal::Pause).await;
                }
            }
            for _ in 0..50 {
                if let Some(latest) = self.tasks.get_task(task_id).await?
                    && latest.status != TaskStatus::Running
                {
                    return Ok(latest);
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            Ok(self.tasks.get_task(task_id).await?.unwrap_or(task))
        } else {
            let paused = self
                .tasks
                .transition_status(
                    task_id,
                    TaskStatus::Paused,
                    "task.paused",
                    serde_json::json!({ "reason": "user_paused" }),
                    correlation_id,
                    None,
                    None,
                    None,
                )
                .await?;
            let _ = self
                .agents
                .set_status_with_correlation(
                    &task.agent_id,
                    AgentStatus::Paused,
                    Some(correlation_id),
                )
                .await;
            Ok(paused)
        }
    }

    pub async fn resume_task(&self, task_id: &str, correlation_id: &str) -> Result<TaskRecord> {
        let task = self
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        if task.status == TaskStatus::Running {
            return Ok(task);
        }
        if task.status != TaskStatus::Paused {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!("cannot resume task in state {}", task.status.as_str()),
            ));
        }

        // E9 / K6 guard: never resume an orphaned subagent whose parent is already failed/cancelled.
        if let Some(ref pid) = task.parent_task_id
            && let Some(parent) = self.tasks.get_task(pid).await?
            && matches!(parent.status, TaskStatus::Cancelled | TaskStatus::Failed)
        {
            let _ = self.cancel_task(task_id, correlation_id).await;
            return Err(CraftoriaError::conflict(
                "PARENT_TASK_TERMINAL",
                format!(
                    "cannot resume subagent task '{task_id}' because parent task '{pid}' is {}",
                    parent.status.as_str()
                ),
            ));
        }

        let ckpt = self
            .tasks
            .load_checkpoint(task_id)
            .await?
            .unwrap_or_default();

        let updated = self
            .tasks
            .transition_status(
                task_id,
                TaskStatus::Running,
                "task.resumed",
                serde_json::json!({
                    "resumed_from_iteration": task.iteration_count,
                    "restored_messages": ckpt.in_loop_messages.len(),
                }),
                correlation_id,
                None,
                None,
                None,
            )
            .await?;

        if task.parent_task_id.is_some() {
            self.spawn_subagent_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Skip,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.in_loop_messages,
            )
            .await;
        } else {
            self.spawn_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Skip,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.is_subagent,
                ckpt.in_loop_messages,
            )
            .await;
        }

        Ok(updated)
    }

    pub async fn retry_task(&self, task_id: &str, correlation_id: &str) -> Result<TaskRecord> {
        let task = self
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        if task.status != TaskStatus::Failed {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!("cannot retry task in state {}", task.status.as_str()),
            ));
        }

        let ckpt = self
            .tasks
            .load_checkpoint(task_id)
            .await?
            .unwrap_or_default();
        self.tasks.clear_error_for_retry(task_id).await?;
        let updated = self
            .tasks
            .transition_status(
                task_id,
                TaskStatus::Planning,
                "task.started",
                serde_json::json!({ "retry": true }),
                correlation_id,
                None,
                None,
                None,
            )
            .await?;

        if task.parent_task_id.is_some() {
            self.spawn_subagent_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Auto,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.in_loop_messages,
            )
            .await;
        } else {
            self.spawn_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Auto,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.is_subagent,
                ckpt.in_loop_messages,
            )
            .await;
        }

        Ok(updated)
    }

    /// Returns true if a worker loop is currently live in memory for `task_id`.
    pub async fn is_task_active(&self, task_id: &str) -> bool {
        self.steering.get_by_task(task_id).await.is_some()
    }

    /// If a task survived a backend restart in `AWAITING_APPROVAL` and its approval was
    /// subsequently decided (moving the task to `RUNNING` in SQLite without an active in-memory
    /// waiter), re-hydrate a worker from its durable checkpoint so the task never strands (`F-07`).
    pub async fn resume_post_restart_decided_task(
        &self,
        task_id: &str,
        decision: &str,
        _correlation_id: &str,
    ) -> Result<bool> {
        if self.is_task_active(task_id).await {
            return Ok(false);
        }
        let Some(task) = self.tasks.get_task(task_id).await? else {
            return Ok(false);
        };
        if task.status != TaskStatus::Running
            || task.prompt_redacted.starts_with("[WORKFLOW APPROVAL GATE]")
        {
            return Ok(false);
        }
        let mut ckpt = self
            .tasks
            .load_checkpoint(task_id)
            .await?
            .unwrap_or_default();
        if decision == "denied" {
            ckpt.in_loop_messages.push(ProviderMessage {
                role: MessageRole::User,
                content: "[SYSTEM NOTICE] A pending tool approval for this task was DENIED by the operator after restart. Do not re-attempt the denied action without explicit user instruction.".to_string(),
                tool_call_id: None,
                tool_calls: Vec::new(),
                attachments: Vec::new(),
            });
        }
        if task.parent_task_id.is_some() {
            self.spawn_subagent_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Skip,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.in_loop_messages,
            )
            .await;
        } else {
            self.spawn_worker(
                task.id,
                ckpt.explicit_model_id,
                PlanningMode::Skip,
                ckpt.file_refs,
                ckpt.attachments,
                ckpt.max_iterations,
                ckpt.is_subagent,
                ckpt.in_loop_messages,
            )
            .await;
        }
        Ok(true)
    }

    pub async fn cancel_task(&self, task_id: &str, correlation_id: &str) -> Result<TaskRecord> {
        let task = self
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        if task.status == TaskStatus::Cancelled {
            return Ok(task);
        }
        if task.status.is_terminal() {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!("task is already terminal ({})", task.status.as_str()),
            ));
        }

        // E9 cascading cancellation: cancel deepest descendants first, then parent.
        let descendants = self.collect_descendant_task_ids(task_id).await?;
        for desc_id in descendants {
            if let Some(handle) = self.steering.get_by_task(&desc_id).await {
                handle.cancel_token.cancel();
            }
            self.tool_executor.cleanup_for_task(&desc_id).await;
            self.context.unload_task_skills(&desc_id).await;
            let _ = self.db_cancel_approvals(&desc_id).await;

            if let Some(desc_task) = self.tasks.get_task(&desc_id).await? {
                if !desc_task.status.is_terminal() {
                    let _ = self
                        .tasks
                        .transition_status(
                            &desc_id,
                            TaskStatus::Cancelled,
                            "task.cancelled",
                            serde_json::json!({
                                "reason": "parent_cancelled",
                                "parent_task_id": task_id,
                            }),
                            correlation_id,
                            None,
                            None,
                            None,
                        )
                        .await;
                }
                let _ = self
                    .agents
                    .set_status_with_correlation(
                        &desc_task.agent_id,
                        AgentStatus::Idle,
                        Some(correlation_id),
                    )
                    .await;
            }
        }

        if let Some(handle) = self.steering.get_by_task(task_id).await {
            handle.cancel_token.cancel();
        }
        self.tool_executor.cleanup_for_task(task_id).await;
        self.context.unload_task_skills(task_id).await;

        // Cancel pending approvals in SQLite cleanly.
        self.db_cancel_approvals(task_id).await?;

        let cancelled = match self.tasks.get_task(task_id).await? {
            Some(cur) if cur.status == TaskStatus::Cancelled => cur,
            _ => {
                self.tasks
                    .transition_status(
                        task_id,
                        TaskStatus::Cancelled,
                        "task.cancelled",
                        serde_json::json!({ "reason": "user_cancelled" }),
                        correlation_id,
                        None,
                        None,
                        None,
                    )
                    .await?
            }
        };

        let _ = self
            .agents
            .set_status_with_correlation(&task.agent_id, AgentStatus::Idle, Some(correlation_id))
            .await;
        Ok(cancelled)
    }

    /// Explicitly fail an active task/subagent and release all handles/child processes (`E7`, `AC-E7-001`).
    pub async fn fail_task_external(
        &self,
        task_id: &str,
        code: &str,
        message: &str,
        correlation_id: &str,
    ) -> Result<TaskRecord> {
        let task = self
            .tasks
            .get_task(task_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"))?;

        if task.status == TaskStatus::Failed {
            return Ok(task);
        }
        if task.status.is_terminal() {
            return Err(CraftoriaError::conflict(
                "INVALID_STATE_TRANSITION",
                format!("task is already terminal ({})", task.status.as_str()),
            ));
        }

        if let Some(handle) = self.steering.get_by_task(task_id).await {
            handle.cancel_token.cancel();
        }
        self.tool_executor.cleanup_for_task(task_id).await;
        self.context.unload_task_skills(task_id).await;
        let _ = self.db_cancel_approvals(task_id).await;

        let scrubbed = self.redactor.redact_str(message);
        let err_json = serde_json::json!({
            "code": code,
            "message": scrubbed,
        });
        let failed = self
            .tasks
            .transition_status(
                task_id,
                TaskStatus::Failed,
                "task.failed",
                err_json.clone(),
                correlation_id,
                None,
                None,
                Some(&err_json),
            )
            .await?;

        let _ = self
            .agents
            .set_status_with_correlation(&task.agent_id, AgentStatus::Failed, Some(correlation_id))
            .await;
        self.record_terminal_error(
            task_id,
            &task.agent_id,
            task.session_id.as_deref(),
            correlation_id,
            code,
            &scrubbed,
        )
        .await;
        Ok(failed)
    }

    async fn collect_descendant_task_ids(&self, root_task_id: &str) -> Result<Vec<String>> {
        let rows = sqlx::query(
            r#"
            WITH RECURSIVE desc_tasks(id, depth) AS (
                SELECT id, 1 FROM tasks WHERE parent_task_id = ?
                UNION ALL
                SELECT t.id, d.depth + 1
                FROM tasks t
                INNER JOIN desc_tasks d ON t.parent_task_id = d.id
            )
            SELECT id FROM desc_tasks ORDER BY depth DESC
            "#,
        )
        .bind(root_task_id)
        .fetch_all(self.tasks.db().read_pool())
        .await?;

        Ok(rows.into_iter().map(|r| r.get("id")).collect())
    }

    async fn db_cancel_approvals(&self, task_id: &str) -> Result<()> {
        let _ = self.approvals.cancel_pending_for_task(task_id).await?;
        Ok(())
    }

    /// Session steering (`M3` clarify including restart-safe resume, `M4` redirect / cancel).
    pub async fn steer_session(
        &self,
        session_id: &str,
        action: SteerAction,
        content: Option<String>,
        correlation_id: &str,
    ) -> Result<TaskRecord> {
        let _ = self.sessions.get(session_id).await?;
        if let Some(handle) = self.steering.get_active_for_session(session_id).await {
            return match action {
                SteerAction::Cancel => self.cancel_task(&handle.task_id, correlation_id).await,
                SteerAction::Redirect => {
                    let text = content.unwrap_or_default();
                    if text.trim().is_empty() {
                        return Err(CraftoriaError::validation(
                            "EMPTY_STEERING_CONTENT",
                            "redirect steering requires non-empty content",
                        ));
                    }
                    let _ = self
                        .history
                        .append(AppendMessageInput {
                            message_id: None,
                            session_id: session_id.to_string(),
                            task_id: Some(handle.task_id.clone()),
                            role: MessageRole::User,
                            content: text.clone(),
                            attachments_json: None,
                            metadata_json: Some(serde_json::json!({ "steering": "redirect" })),
                            correlation_id: correlation_id.to_string(),
                        })
                        .await?;
                    let _ = self
                        .tasks
                        .append_event(
                            &handle.task_id,
                            "task.steered",
                            serde_json::json!({
                                "steering": "redirect",
                                "content": self.redactor.redact_str(&text),
                            }),
                            correlation_id,
                        )
                        .await;
                    let _ = handle.steer_tx.send(SteeringSignal::Redirect(text)).await;
                    self.tasks
                        .get_task(&handle.task_id)
                        .await?
                        .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task missing"))
                }
                SteerAction::Clarify => {
                    let text = content.unwrap_or_default();
                    if text.trim().is_empty() {
                        return Err(CraftoriaError::validation(
                            "EMPTY_CLARIFICATION",
                            "clarify reply cannot be empty",
                        ));
                    }
                    let _ = self
                        .history
                        .append(AppendMessageInput {
                            message_id: None,
                            session_id: session_id.to_string(),
                            task_id: Some(handle.task_id.clone()),
                            role: MessageRole::User,
                            content: text.clone(),
                            attachments_json: None,
                            metadata_json: Some(serde_json::json!({ "steering": "clarify" })),
                            correlation_id: correlation_id.to_string(),
                        })
                        .await?;
                    let _ = self
                        .tasks
                        .append_event(
                            &handle.task_id,
                            "task.clarified",
                            serde_json::json!({
                                "steering": "clarify",
                                "content": self.redactor.redact_str(&text),
                            }),
                            correlation_id,
                        )
                        .await;
                    let _ = handle.steer_tx.send(SteeringSignal::Clarify(text)).await;
                    self.tasks
                        .get_task(&handle.task_id)
                        .await?
                        .ok_or_else(|| CraftoriaError::not_found("TASK_NOT_FOUND", "task missing"))
                }
            };
        }

        // Durable fallback when task survived restart (`WAITING_FOR_INPUT`, `PAUSED`, or idempotent `CANCELLED`).
        match action {
            SteerAction::Cancel => {
                if let Some(active_db) = self
                    .tasks
                    .get_latest_session_task_by_statuses(
                        session_id,
                        &[
                            TaskStatus::Created,
                            TaskStatus::Planning,
                            TaskStatus::Running,
                            TaskStatus::Paused,
                            TaskStatus::AwaitingApproval,
                            TaskStatus::WaitingForInput,
                        ],
                    )
                    .await?
                {
                    return self.cancel_task(&active_db.id, correlation_id).await;
                }
                if let Some(cancelled) = self
                    .tasks
                    .get_latest_session_task_by_statuses(session_id, &[TaskStatus::Cancelled])
                    .await?
                {
                    return Ok(cancelled);
                }
                Err(CraftoriaError::conflict(
                    "NO_ACTIVE_TASK",
                    format!("session '{session_id}' has no active task"),
                ))
            }
            SteerAction::Clarify | SteerAction::Redirect => {
                let text = content.unwrap_or_default();
                if text.trim().is_empty() {
                    return Err(CraftoriaError::validation(
                        "EMPTY_CLARIFICATION",
                        "steering/clarify reply cannot be empty",
                    ));
                }
                if let Some(waiting) = self
                    .tasks
                    .get_latest_session_task_by_statuses(session_id, &[TaskStatus::WaitingForInput])
                    .await?
                {
                    return self
                        .resume_persisted_clarify(waiting, session_id, text, action, correlation_id)
                        .await;
                }
                if action == SteerAction::Redirect
                    && let Some(paused) = self
                        .tasks
                        .get_latest_session_task_by_statuses(session_id, &[TaskStatus::Paused])
                        .await?
                {
                    let _ = self
                        .history
                        .append(AppendMessageInput {
                            message_id: None,
                            session_id: session_id.to_string(),
                            task_id: Some(paused.id.clone()),
                            role: MessageRole::User,
                            content: text.clone(),
                            attachments_json: None,
                            metadata_json: Some(serde_json::json!({ "steering": "redirect" })),
                            correlation_id: correlation_id.to_string(),
                        })
                        .await?;
                    let mut ckpt = self
                        .tasks
                        .load_checkpoint(&paused.id)
                        .await?
                        .unwrap_or_default();
                    ckpt.in_loop_messages.push(ProviderMessage {
                        role: MessageRole::User,
                        content: format!(
                            "[LIVE STEERING INSTRUCTION] {}",
                            self.redactor.redact_str(&text)
                        ),
                        tool_call_id: None,
                        tool_calls: Vec::new(),
                        attachments: Vec::new(),
                    });
                    self.tasks.save_checkpoint(&paused.id, &ckpt).await?;
                    let _ = self
                        .tasks
                        .append_event(
                            &paused.id,
                            "task.steered",
                            serde_json::json!({ "steering": "redirect", "resumed_from_pause": true }),
                            correlation_id,
                        )
                        .await;
                    return self.resume_task(&paused.id, correlation_id).await;
                }
                Err(CraftoriaError::conflict(
                    "NO_ACTIVE_TASK",
                    format!("session '{session_id}' has no active task"),
                ))
            }
        }
    }

    async fn resume_persisted_clarify(
        &self,
        waiting: TaskRecord,
        session_id: &str,
        reply: String,
        action: SteerAction,
        correlation_id: &str,
    ) -> Result<TaskRecord> {
        let mode_label = match action {
            SteerAction::Redirect => "redirect",
            _ => "clarify",
        };
        let _ = self
            .history
            .append(AppendMessageInput {
                message_id: None,
                session_id: session_id.to_string(),
                task_id: Some(waiting.id.clone()),
                role: MessageRole::User,
                content: reply.clone(),
                attachments_json: None,
                metadata_json: Some(serde_json::json!({ "steering": mode_label })),
                correlation_id: correlation_id.to_string(),
            })
            .await?;

        let mut ckpt = self
            .tasks
            .load_checkpoint(&waiting.id)
            .await?
            .unwrap_or_default();
        let redacted_reply = self.redactor.redact_str(&reply);
        let pending_tool_call_id = find_unanswered_ask_user_call_id(&ckpt.in_loop_messages);
        if let Some(call_id) = pending_tool_call_id {
            ckpt.in_loop_messages.push(ProviderMessage {
                role: MessageRole::Tool,
                content: serde_json::json!({
                    "status": "clarification_answered",
                    "user_reply": redacted_reply,
                })
                .to_string(),
                tool_call_id: Some(call_id),
                tool_calls: Vec::new(),
                attachments: Vec::new(),
            });
        } else {
            ckpt.in_loop_messages.push(ProviderMessage {
                role: MessageRole::User,
                content: format!("[USER CLARIFICATION REPLY] {redacted_reply}"),
                tool_call_id: None,
                tool_calls: Vec::new(),
                attachments: Vec::new(),
            });
        }
        self.tasks.save_checkpoint(&waiting.id, &ckpt).await?;

        let updated = self
            .tasks
            .transition_status(
                &waiting.id,
                TaskStatus::Running,
                "task.resumed",
                serde_json::json!({
                    "clarification_received": true,
                    "persisted_recovery_resume": true,
                }),
                correlation_id,
                None,
                None,
                None,
            )
            .await?;
        let _ = self
            .agents
            .set_status_with_correlation(
                &waiting.agent_id,
                AgentStatus::Running,
                Some(correlation_id),
            )
            .await;

        self.spawn_worker(
            waiting.id,
            ckpt.explicit_model_id,
            PlanningMode::Auto,
            ckpt.file_refs,
            Vec::new(),
            ckpt.max_iterations,
            ckpt.is_subagent,
            ckpt.in_loop_messages,
        )
        .await;

        Ok(updated)
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_worker(
        &self,
        task_id: String,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        attachments: Vec<MediaAttachment>,
        max_iterations: Option<u32>,
        is_subagent: bool,
        initial_in_loop_messages: Vec<ProviderMessage>,
    ) {
        let engine = self.clone();
        tokio::spawn(async move {
            let permit = match engine.concurrency_sem.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => return,
            };
            if let Err(err) = engine
                .run_task_loop(
                    &task_id,
                    explicit_model_id,
                    planning_mode,
                    file_refs,
                    attachments,
                    max_iterations,
                    is_subagent,
                    initial_in_loop_messages,
                )
                .await
            {
                error!(task_id = %task_id, error = %err, "agent runtime loop terminated with error");
            }
            drop(permit);
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_subagent_inline(
        &self,
        task_id: String,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        attachments: Vec<MediaAttachment>,
        max_iterations: Option<u32>,
        initial_in_loop_messages: Vec<ProviderMessage>,
    ) {
        let permit = match self.subagent_sem.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => return,
        };
        if let Err(err) = self
            .run_task_loop(
                &task_id,
                explicit_model_id,
                planning_mode,
                file_refs,
                attachments,
                max_iterations,
                true,
                initial_in_loop_messages,
            )
            .await
        {
            error!(task_id = %task_id, error = %err, "subagent runtime loop terminated with error");
        }
        drop(permit);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_subagent_worker(
        &self,
        task_id: String,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        attachments: Vec<MediaAttachment>,
        max_iterations: Option<u32>,
        initial_in_loop_messages: Vec<ProviderMessage>,
    ) {
        let engine = self.clone();
        tokio::spawn(async move {
            engine
                .run_subagent_inline(
                    task_id,
                    explicit_model_id,
                    planning_mode,
                    file_refs,
                    attachments,
                    max_iterations,
                    initial_in_loop_messages,
                )
                .await;
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_task_loop(
        &self,
        task_id: &str,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        attachments: Vec<MediaAttachment>,
        max_iterations_override: Option<u32>,
        is_subagent: bool,
        initial_in_loop_messages: Vec<ProviderMessage>,
    ) -> Result<()> {
        let mut task = match self.tasks.get_task(task_id).await? {
            Some(t) => t,
            None => return Ok(()),
        };
        // Never execute a task that was already cancelled/completed/failed while waiting in queue (`F-07`).
        if matches!(
            task.status,
            TaskStatus::Cancelled | TaskStatus::Completed | TaskStatus::Failed
        ) {
            return Ok(());
        }

        let span_started_at =
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let span_timer = Instant::now();
        let task_span = info_span!(
            "agent.task",
            task_id = %task.id,
            agent_id = %task.agent_id,
            correlation_id = %task.correlation_id,
            is_subagent = is_subagent,
        );

        let (cancel, mut steer_rx) = self
            .steering
            .register(task.id.clone(), task.session_id.clone())
            .await;

        let res = self
            .execute_loop_inner(
                &mut task,
                explicit_model_id,
                planning_mode,
                file_refs,
                attachments,
                max_iterations_override,
                is_subagent,
                initial_in_loop_messages,
                cancel.clone(),
                &mut steer_rx,
            )
            .instrument(task_span)
            .await;

        let duration_ms = span_timer.elapsed().as_millis() as u64;
        let span_ended_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

        self.steering.unregister(&task.id).await;
        self.context.unload_task_skills(&task.id).await;
        self.tool_executor.cleanup_for_task(&task.id).await;
        let mut latest_task = self.tasks.get_task(&task.id).await.ok().flatten();
        if let Err(ref err) = res
            && let Some(ref latest) = latest_task
            && matches!(
                latest.status,
                TaskStatus::Created | TaskStatus::Planning | TaskStatus::Running
            )
        {
            let _ = self
                .fail_task(
                    &task.id,
                    &task.correlation_id,
                    "RUNTIME_LOOP_ERROR",
                    &err.client_message(),
                )
                .await;
            latest_task = self.tasks.get_task(&task.id).await.ok().flatten();
        }
        let other_active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND id != ? AND status IN ('PLANNING', 'RUNNING')",
        )
        .bind(&task.agent_id)
        .bind(&task.id)
        .fetch_one(self.tasks.db().read_pool())
        .await
        .unwrap_or(0);
        let final_agent_status = if other_active > 0 {
            AgentStatus::Running
        } else {
            match latest_task.as_ref() {
                Some(latest) => match latest.status {
                    TaskStatus::Paused => AgentStatus::Paused,
                    TaskStatus::WaitingForInput | TaskStatus::AwaitingApproval => {
                        AgentStatus::Waiting
                    }
                    TaskStatus::Failed => AgentStatus::Failed,
                    _ => AgentStatus::Idle,
                },
                None => AgentStatus::Idle,
            }
        };
        let span_status = match latest_task.as_ref().map(|t| t.status) {
            Some(TaskStatus::Cancelled) => TraceSpanStatus::Cancelled,
            Some(TaskStatus::Failed) => TraceSpanStatus::Error,
            _ if res.is_err() => TraceSpanStatus::Error,
            _ => TraceSpanStatus::Ok,
        };
        if let Some(ref traces) = self.traces {
            let _ = traces
                .record_span(RecordSpanInput {
                    correlation_id: task.correlation_id.clone(),
                    causation_id: task.causation_id.clone(),
                    parent_span_id: None,
                    task_id: Some(task.id.clone()),
                    agent_id: Some(task.agent_id.clone()),
                    span_name: if is_subagent {
                        "subagent.run".to_string()
                    } else {
                        "agent.task_loop".to_string()
                    },
                    span_kind: if is_subagent {
                        TraceSpanKind::SubagentDelegation
                    } else {
                        TraceSpanKind::Task
                    },
                    status: span_status,
                    started_at: span_started_at,
                    ended_at: span_ended_at,
                    duration_ms,
                    attributes_json: serde_json::json!({
                        "session_id": task.session_id,
                        "is_subagent": is_subagent,
                        "final_status": latest_task.as_ref().map(|t| t.status.as_str()),
                    }),
                })
                .await;
        }
        let _ = self
            .agents
            .set_status_with_correlation(
                &task.agent_id,
                final_agent_status,
                Some(&task.correlation_id),
            )
            .await;
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_loop_inner(
        &self,
        task: &mut TaskRecord,
        explicit_model_id: Option<String>,
        planning_mode: PlanningMode,
        file_refs: Vec<String>,
        attachments: Vec<MediaAttachment>,
        max_iterations_override: Option<u32>,
        is_subagent: bool,
        initial_in_loop_messages: Vec<ProviderMessage>,
        cancel: CancellationToken,
        steer_rx: &mut tokio::sync::mpsc::Receiver<SteeringSignal>,
    ) -> Result<()> {
        let agent = self
            .agents
            .get_agent(&task.agent_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("AGENT_NOT_FOUND", "agent missing"))?;
        let role = self
            .agents
            .get_role(&agent.role_id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("ROLE_NOT_FOUND", "agent role missing"))?;

        let workspace_root = if let Some(ws_id) = &task.workspace_id {
            self.workspaces.get_workspace_root(ws_id).await?
        } else {
            None
        };

        let max_iterations = max_iterations_override
            .or_else(|| {
                agent
                    .config_json
                    .get("max_reasoning_iterations")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as u32)
            })
            .unwrap_or(self.runtime_cfg.max_reasoning_iterations)
            .min(self.runtime_cfg.hard_max_reasoning_iterations)
            .max(1);

        let _ = self
            .agents
            .set_status_with_correlation(
                &agent.id,
                AgentStatus::Running,
                Some(&task.correlation_id),
            )
            .await;

        // 1. PLANNING phase (`A2`)
        if task.status == TaskStatus::Created {
            *task = self
                .tasks
                .transition_status(
                    &task.id,
                    TaskStatus::Planning,
                    "task.started",
                    serde_json::json!({ "agent_id": agent.id }),
                    &task.correlation_id,
                    None,
                    None,
                    None,
                )
                .await?;
        }

        let mut active_plan = task.plan_json.clone();
        if task.status == TaskStatus::Planning {
            if let Some(plan) = &active_plan {
                self.planner
                    .persist_plan(&task.id, plan, "task.plan_created", &task.correlation_id)
                    .await?;
            } else if planning_mode == PlanningMode::Required {
                match self
                    .planner
                    .create_structured_plan(
                        &task.id,
                        task.session_id.as_deref(),
                        &agent.id,
                        task.workspace_id.as_deref(),
                        &task.correlation_id,
                        &task.prompt_redacted,
                        explicit_model_id
                            .as_deref()
                            .or(agent.preferred_model_id.as_deref()),
                        role.default_model_id.as_deref(),
                    )
                    .await
                {
                    Ok(plan) => {
                        active_plan = Some(plan);
                    }
                    Err(err) => {
                        self.fail_task(
                            &task.id,
                            &task.correlation_id,
                            "PLANNING_FAILED",
                            &err.client_message(),
                        )
                        .await?;
                        return Ok(());
                    }
                }
            }

            *task = self
                .tasks
                .transition_status(
                    &task.id,
                    TaskStatus::Running,
                    "task.progress_updated",
                    serde_json::json!({ "phase": "running" }),
                    &task.correlation_id,
                    None,
                    None,
                    None,
                )
                .await?;
        }

        let mut in_loop_messages: Vec<ProviderMessage> = initial_in_loop_messages;
        let has_vision = attachments.iter().any(|a| a.attachment_type == "image");
        let has_audio = attachments.iter().any(|a| a.attachment_type == "audio");

        loop {
            // Drain pending steering signals at turn boundary (`M4`, `F9`).
            while let Ok(sig) = steer_rx.try_recv() {
                match sig {
                    SteeringSignal::Pause => {
                        let _ = self
                            .tasks
                            .save_checkpoint(
                                &task.id,
                                &TaskCheckpoint {
                                    in_loop_messages: in_loop_messages.clone(),
                                    explicit_model_id: explicit_model_id.clone(),
                                    file_refs: file_refs.clone(),
                                    attachments: attachments.clone(),
                                    max_iterations: max_iterations_override,
                                    is_subagent,
                                },
                            )
                            .await;
                        let _ = self
                            .tasks
                            .transition_status(
                                &task.id,
                                TaskStatus::Paused,
                                "task.paused",
                                serde_json::json!({
                                    "reason": "steering_pause",
                                    "checkpoint_messages": in_loop_messages.len(),
                                }),
                                &task.correlation_id,
                                None,
                                None,
                                None,
                            )
                            .await;
                        return Ok(());
                    }
                    SteeringSignal::Redirect(text) => {
                        in_loop_messages.push(ProviderMessage {
                            role: MessageRole::User,
                            content: format!(
                                "[LIVE STEERING INSTRUCTION] {}",
                                self.redactor.redact_str(&text)
                            ),
                            tool_call_id: None,
                            tool_calls: Vec::new(),
                            attachments: Vec::new(),
                        });
                    }
                    SteeringSignal::Clarify(_) => {}
                }
            }

            if cancel.is_cancelled() {
                self.cancel_in_loop(task).await;
                return Ok(());
            }

            let iteration = self.tasks.increment_iteration(&task.id).await?;
            if iteration > max_iterations {
                self.fail_task(
                    &task.id,
                    &task.correlation_id,
                    "MAX_ITERATIONS_EXCEEDED",
                    &format!("task exceeded maximum iteration limit ({max_iterations})"),
                )
                .await?;
                return Ok(());
            }

            // Permitted tool schemas (`D10`, `D9`, `M7`, `E1`, `E4`)
            let effective_profile = self.resolve_effective_profile(task, &agent, &role).await?;
            let tool_schemas = self
                .tools_registry
                .schemas_for_profile(effective_profile.as_ref())
                .await?;

            let req_caps = RequiredCapabilities {
                streaming: true,
                tools: !tool_schemas.is_empty(),
                vision: has_vision,
                audio: has_audio,
                ..Default::default()
            };

            let candidates = match self
                .providers
                .router()
                .resolve_route(
                    explicit_model_id.as_deref(),
                    agent.preferred_model_id.as_deref(),
                    role.default_model_id.as_deref(),
                    &req_caps,
                )
                .await
            {
                Ok(c) => c,
                Err(err) => {
                    let err_code = if err.error_code() == "CAPABILITY_MISMATCH" {
                        "CAPABILITY_MISMATCH"
                    } else {
                        "PROVIDER_UNAVAILABLE"
                    };
                    self.fail_task(
                        &task.id,
                        &task.correlation_id,
                        err_code,
                        &err.client_message(),
                    )
                    .await?;
                    return Ok(());
                }
            };

            let primary_model = &candidates[0].model;
            let resolved_user_id = {
                let owner_uid: Option<String> =
                    sqlx::query_scalar("SELECT id FROM users ORDER BY created_at ASC LIMIT 1")
                        .fetch_optional(self.tasks.db().read_pool())
                        .await
                        .ok()
                        .flatten();
                match owner_uid {
                    Some(uid) => {
                        let has_user_mems: i64 = sqlx::query_scalar(
                            "SELECT COUNT(*) FROM memories WHERE scope_type = 'user' AND scope_id = ? AND superseded_by IS NULL",
                        )
                        .bind(&uid)
                        .fetch_one(self.tasks.db().read_pool())
                        .await
                        .unwrap_or(0);
                        if has_user_mems > 0 {
                            uid
                        } else {
                            "default".to_string()
                        }
                    }
                    None => "default".to_string(),
                }
            };
            let assembled = self
                .context
                .assemble(ContextAssemblyInput {
                    user_id: &resolved_user_id,
                    session_id: task.session_id.as_deref(),
                    task_id: &task.id,
                    agent_id: &agent.id,
                    workspace_id: task.workspace_id.as_deref(),
                    role_system_prompt: &role.system_prompt,
                    current_prompt: &task.prompt_redacted,
                    file_refs: &file_refs,
                    attachments: &attachments,
                    active_plan: active_plan.as_ref(),
                    in_loop_messages: &in_loop_messages,
                    tools: tool_schemas,
                    target_context_window: primary_model.context_window,
                    max_output_tokens: self.runtime_cfg.default_max_output_tokens,
                    preferred_model_id: explicit_model_id
                        .as_deref()
                        .or(agent.preferred_model_id.as_deref()),
                    role_model_id: role.default_model_id.as_deref(),
                    correlation_id: &task.correlation_id,
                    is_subagent,
                })
                .await?;

            if assembled.compacted_this_turn {
                let _ = self
                    .tasks
                    .append_event(
                        &task.id,
                        "context.compacted",
                        serde_json::json!({ "iteration": iteration }),
                        &task.correlation_id,
                    )
                    .await;
            }

            let stream_msg_id = format!("msg_{}", new_id());
            let (stream_tx, stream_handle) = StreamCoordinator::spawn_forwarder(
                self.events.clone(),
                self.redactor.clone(),
                task.id.clone(),
                task.session_id.clone(),
                stream_msg_id.clone(),
                primary_model.id.clone(),
                task.correlation_id.clone(),
            );

            let chat_req = NormalizedChatRequest {
                model_name: primary_model.model_name.clone(),
                messages: assembled.messages,
                tools: assembled.tools,
                temperature: None,
                max_tokens: Some(self.runtime_cfg.default_max_output_tokens),
                stream: true,
            };

            let mut redirected: Option<String> = None;
            let mut paused = false;

            let call_outcome = tokio::select! {
                _ = cancel.cancelled() => {
                    self.events.publish_stream(StreamFrame::Cancelled {
                        task_id: task.id.clone(),
                        session_id: task.session_id.clone(),
                        message_id: stream_msg_id.clone(),
                        code: "TASK_CANCELLED".into(),
                        message: "task cancelled during model execution".into(),
                        correlation_id: task.correlation_id.clone(),
                    });
                    stream_handle.abort();
                    self.cancel_in_loop(task).await;
                    return Ok(());
                }
                sig = recv_loop_interrupt(steer_rx) => {
                    match sig {
                        Some(SteeringSignal::Redirect(text)) => {
                            redirected = Some(text);
                        }
                        Some(SteeringSignal::Pause) => {
                            paused = true;
                        }
                        _ => {}
                    }
                    Err(CraftoriaError::Internal("interrupted by steering".into()))
                }
                res = self.providers.execute_with_fallback_cancellable(
                    Some(&task.id),
                    task.session_id.as_deref(),
                    Some(&agent.id),
                    task.workspace_id.as_deref(),
                    &task.correlation_id,
                    explicit_model_id.as_deref(),
                    agent.preferred_model_id.as_deref(),
                    role.default_model_id.as_deref(),
                    &req_caps,
                    chat_req,
                    Some(stream_tx),
                    Some(cancel.clone()),
                ) => res,
            };

            if paused {
                stream_handle.abort();
                let _ = self
                    .tasks
                    .save_checkpoint(
                        &task.id,
                        &TaskCheckpoint {
                            in_loop_messages: in_loop_messages.clone(),
                            explicit_model_id: explicit_model_id.clone(),
                            file_refs: file_refs.clone(),
                            attachments: attachments.clone(),
                            max_iterations: max_iterations_override,
                            is_subagent,
                        },
                    )
                    .await;
                let _ = self
                    .tasks
                    .transition_status(
                        &task.id,
                        TaskStatus::Paused,
                        "task.paused",
                        serde_json::json!({
                            "reason": "steering_pause",
                            "checkpoint_messages": in_loop_messages.len(),
                        }),
                        &task.correlation_id,
                        None,
                        None,
                        None,
                    )
                    .await;
                return Ok(());
            }

            if let Some(text) = redirected {
                stream_handle.abort();
                self.events.publish_stream(StreamFrame::Cancelled {
                    task_id: task.id.clone(),
                    session_id: task.session_id.clone(),
                    message_id: stream_msg_id,
                    code: "STREAM_REDIRECTED".into(),
                    message: "stream interrupted by live user redirect".into(),
                    correlation_id: task.correlation_id.clone(),
                });
                in_loop_messages.push(ProviderMessage {
                    role: MessageRole::User,
                    content: format!(
                        "[LIVE STEERING INSTRUCTION] {}",
                        self.redactor.redact_str(&text)
                    ),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                });
                continue;
            }

            let routed = match call_outcome {
                Ok(r) => {
                    let _ = stream_handle.await;
                    r
                }
                Err(err) => {
                    let _ = stream_handle.await;
                    let msg = err.client_message();
                    self.events.publish_stream(StreamFrame::Error {
                        task_id: task.id.clone(),
                        session_id: task.session_id.clone(),
                        message_id: stream_msg_id,
                        code: "PROVIDER_ERROR".into(),
                        message: msg.clone(),
                        correlation_id: task.correlation_id.clone(),
                    });
                    if matches!(
                        err,
                        CraftoriaError::ProviderUnavailable {
                            code: "COMPUTE_BUDGET_EXCEEDED_PAUSE",
                            ..
                        }
                    ) {
                        let _ = self
                            .tasks
                            .save_checkpoint(
                                &task.id,
                                &TaskCheckpoint {
                                    in_loop_messages: in_loop_messages.clone(),
                                    explicit_model_id: explicit_model_id.clone(),
                                    file_refs: file_refs.clone(),
                                    attachments: attachments.clone(),
                                    max_iterations: max_iterations_override,
                                    is_subagent,
                                },
                            )
                            .await;
                        let _ = self
                            .tasks
                            .transition_status(
                                &task.id,
                                TaskStatus::Paused,
                                "task.paused",
                                serde_json::json!({ "reason": msg }),
                                &task.correlation_id,
                                None,
                                None,
                                None,
                            )
                            .await;
                    } else {
                        self.fail_task(&task.id, &task.correlation_id, "PROVIDER_ERROR", &msg)
                            .await?;
                    }
                    return Ok(());
                }
            };

            // Persist F8 retry attempts & A7 fallback switch events (`FR-A7-002`, `FR-F8-002`).
            for attempt in routed.attempts.iter().filter(|a| !a.succeeded) {
                let _ = self
                    .tasks
                    .append_event(
                        &task.id,
                        "retry.attempted",
                        serde_json::json!({
                            "provider_id": attempt.provider_id,
                            "model_id": attempt.model_id,
                            "attempt": attempt.attempt,
                            "error": attempt.error,
                        }),
                        &task.correlation_id,
                    )
                    .await;
            }
            for sw in &routed.fallback_switches {
                let _ = self
                    .tasks
                    .append_event(
                        &task.id,
                        "provider.fallback_triggered",
                        serde_json::json!({
                            "from_model_id": sw.from_model_id,
                            "to_model_id": sw.to_model_id,
                            "reason": sw.reason,
                        }),
                        &task.correlation_id,
                    )
                    .await;
            }

            // Final response (no tool calls)
            if routed.response.tool_calls.is_empty() {
                if let Some(plan) = &active_plan
                    && plan.has_failed_or_blocked_steps()
                {
                    self.fail_task(
                        &task.id,
                        &task.correlation_id,
                        "PLAN_STEP_FAILED",
                        "one or more plan steps failed without recovery; task cannot complete",
                    )
                    .await?;
                    return Ok(());
                }

                let scrubbed_answer = self.redactor.redact_str(&routed.response.content);
                let mut tts_artifact_id: Option<String> = None;
                let mut assistant_attachments: Option<serde_json::Value> = None;

                if let Some(session_id) = &task.session_id {
                    // Optional `J6` speech synthesis when triggering user message requested `tts: true`.
                    if let Some(mm) = &self.multimodal
                        && !scrubbed_answer.trim().is_empty()
                        && let Some((voice, format, tts_model_id)) =
                            self.lookup_session_tts_request(session_id).await
                        && let Some(tts_out) = mm
                            .try_synthesize_speech_optional(
                                crate::multimodal::SynthesizeSpeechInput {
                                    text: scrubbed_answer.clone(),
                                    voice,
                                    format,
                                    filename: None,
                                    explicit_model_id: tts_model_id,
                                    task_id: Some(task.id.clone()),
                                    session_id: Some(session_id.clone()),
                                    agent_id: Some(agent.id.clone()),
                                    workspace_id: task.workspace_id.clone(),
                                    title: Some("Assistant Reply Audio".to_string()),
                                    correlation_id: task.correlation_id.clone(),
                                },
                            )
                            .await
                    {
                        tts_artifact_id = Some(tts_out.artifact_id.clone());
                        assistant_attachments = Some(serde_json::json!({
                            "audio": {
                                "artifact_id": tts_out.artifact_id,
                                "mime_type": tts_out.mime_type,
                                "format": tts_out.format,
                                "download_url": tts_out.download_url,
                                "size_bytes": tts_out.size_bytes,
                            }
                        }));
                    }

                    self.history
                        .append(AppendMessageInput {
                            message_id: Some(stream_msg_id),
                            session_id: session_id.clone(),
                            task_id: Some(task.id.clone()),
                            role: MessageRole::Assistant,
                            content: scrubbed_answer.clone(),
                            attachments_json: assistant_attachments,
                            metadata_json: Some(serde_json::json!({
                                "provider_id": routed.provider_id,
                                "model_id": routed.model_id,
                                "input_tokens": routed.response.usage.input_tokens,
                                "output_tokens": routed.response.usage.output_tokens,
                                "tts_artifact_id": tts_artifact_id,
                            })),
                            correlation_id: task.correlation_id.clone(),
                        })
                        .await?;
                }

                self.tool_executor.cleanup_for_task(&task.id).await;
                if !is_subagent && let Some(ref learner) = self.self_learning {
                    if let Err(err) = learner
                        .observe_completed_task(
                            &task.id,
                            &agent.id,
                            &task.prompt_redacted,
                            &task.correlation_id,
                        )
                        .await
                    {
                        warn!(task_id = %task.id, error = %err, "M1 self-learning observation skipped");
                    }
                }

                *task = self
                    .tasks
                    .transition_status(
                        &task.id,
                        TaskStatus::Completed,
                        "task.completed",
                        serde_json::json!({
                            "iteration_count": iteration,
                            "model_id": routed.model_id,
                            "tts_artifact_id": tts_artifact_id,
                        }),
                        &task.correlation_id,
                        None,
                        Some(&scrubbed_answer),
                        None,
                    )
                    .await?;

                info!(task_id = %task.id, iterations = iteration, "task completed cleanly");
                return Ok(());
            }

            // Tool calls requested (`A3`)
            in_loop_messages.push(ProviderMessage {
                role: MessageRole::Assistant,
                content: routed.response.content.clone(),
                tool_call_id: None,
                tool_calls: routed.response.tool_calls.clone(),
                attachments: Vec::new(),
            });

            let tool_ctx = ToolContext {
                task_id: task.id.clone(),
                agent_id: agent.id.clone(),
                session_id: task.session_id.clone(),
                workspace_id: task.workspace_id.clone(),
                workspace_root: workspace_root.clone(),
                correlation_id: task.correlation_id.clone(),
            };

            for tc in routed.response.tool_calls {
                if cancel.is_cancelled() {
                    self.cancel_in_loop(task).await;
                    return Ok(());
                }

                let outcome = self
                    .tool_executor
                    .execute_with_profile(
                        &tool_ctx,
                        &tc.id,
                        &tc.name,
                        tc.arguments.clone(),
                        effective_profile.as_ref(),
                        cancel.clone(),
                    )
                    .await?;

                if outcome.cancelled {
                    self.cancel_in_loop(task).await;
                    return Ok(());
                }

                let mut final_tool_output = outcome.output_for_model.clone();

                if let Some(sig) = outcome.control_signal {
                    match sig {
                        ToolControlSignal::PlanUpdated { plan } => {
                            let ev_type = if active_plan.is_some() {
                                "task.plan_revised"
                            } else {
                                "task.plan_created"
                            };
                            self.planner
                                .persist_plan(&task.id, &plan, ev_type, &task.correlation_id)
                                .await?;
                            active_plan = Some(plan);
                        }
                        ToolControlSignal::ClarifyRequested { question, choices } => {
                            let scrubbed_q = self.redactor.redact_str(&question);
                            if let Ok(mut tx) = self.tasks.db().begin_write().await {
                                let _ = sqlx::query(
                                    "INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at) VALUES (?, 'input', 'info', ?, ?, ?, ?)",
                                )
                                .bind(format!("ntf_{}", new_id()))
                                .bind("Clarification requested")
                                .bind(&scrubbed_q)
                                .bind(&task.id)
                                .bind(crate::core::ids::now_utc_iso())
                                .execute(&mut *tx)
                                .await;
                                let _ = tx.commit().await;
                            }

                            let _ = self
                                .tasks
                                .save_checkpoint(
                                    &task.id,
                                    &TaskCheckpoint {
                                        in_loop_messages: in_loop_messages.clone(),
                                        explicit_model_id: explicit_model_id.clone(),
                                        file_refs: file_refs.clone(),
                                        attachments: attachments.clone(),
                                        max_iterations: max_iterations_override,
                                        is_subagent,
                                    },
                                )
                                .await;

                            *task = self
                                .tasks
                                .transition_status(
                                    &task.id,
                                    TaskStatus::WaitingForInput,
                                    "task.progress_updated",
                                    serde_json::json!({
                                        "waiting_for_input": true,
                                        "question": scrubbed_q,
                                        "choices": choices,
                                    }),
                                    &task.correlation_id,
                                    None,
                                    None,
                                    None,
                                )
                                .await?;
                            let _ = self
                                .agents
                                .set_status_with_correlation(
                                    &agent.id,
                                    AgentStatus::Waiting,
                                    Some(&task.correlation_id),
                                )
                                .await;

                            self.events.publish(EventEnvelope::new(
                                "notification.created",
                                "agent-runtime",
                                SourceDomain::Agent,
                                task.id.clone(),
                                task.correlation_id.clone(),
                                None,
                                serde_json::json!({
                                    "category": "input",
                                    "task_id": task.id,
                                    "question": scrubbed_q,
                                }),
                            ));

                            let reply = tokio::select! {
                                _ = cancel.cancelled() => {
                                    self.cancel_in_loop(task).await;
                                    return Ok(());
                                }
                                msg = steer_rx.recv() => {
                                    match msg {
                                        Some(SteeringSignal::Clarify(ans)) => ans,
                                        Some(SteeringSignal::Redirect(ans)) => ans,
                                        Some(SteeringSignal::Pause) => {
                                            let _ = self.tasks.transition_status(
                                                &task.id,
                                                TaskStatus::Paused,
                                                "task.paused",
                                                serde_json::json!({ "reason": "paused_waiting_for_input" }),
                                                &task.correlation_id,
                                                None,
                                                None,
                                                None,
                                            ).await;
                                            return Ok(());
                                        }
                                        None => return Ok(()),
                                    }
                                }
                            };

                            *task = self
                                .tasks
                                .transition_status(
                                    &task.id,
                                    TaskStatus::Running,
                                    "task.resumed",
                                    serde_json::json!({ "clarification_received": true }),
                                    &task.correlation_id,
                                    None,
                                    None,
                                    None,
                                )
                                .await?;
                            let _ = self
                                .agents
                                .set_status_with_correlation(
                                    &agent.id,
                                    AgentStatus::Running,
                                    Some(&task.correlation_id),
                                )
                                .await;

                            final_tool_output = serde_json::json!({
                                "status": "clarification_answered",
                                "user_reply": self.redactor.redact_str(&reply),
                            })
                            .to_string();
                        }
                    }
                }

                // If a structured plan has an active in-progress step and the tool failed,
                // mark that step Failed so dependent steps cannot report false completion (`AC-A2-002`).
                if !outcome.succeeded
                    && let Some(ref mut plan) = active_plan
                    && let Some(in_prog_id) = plan
                        .steps
                        .iter()
                        .find(|s| s.status == PlanStepStatus::InProgress)
                        .map(|s| s.step_id.clone())
                {
                    let _ = self
                        .planner
                        .mark_step(
                            &task.id,
                            plan,
                            &in_prog_id,
                            PlanStepStatus::Failed,
                            Some("tool execution failed".into()),
                            &task.correlation_id,
                        )
                        .await;
                }

                in_loop_messages.push(ProviderMessage {
                    role: MessageRole::Tool,
                    content: final_tool_output,
                    tool_call_id: Some(tc.id),
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                });
            }

            // Persist durable checkpoint after completed tool steps (`F9`, `K6`).
            let _ = self
                .tasks
                .save_checkpoint(
                    &task.id,
                    &TaskCheckpoint {
                        in_loop_messages: in_loop_messages.clone(),
                        explicit_model_id: explicit_model_id.clone(),
                        file_refs: file_refs.clone(),
                        attachments: attachments.clone(),
                        max_iterations: max_iterations_override,
                        is_subagent,
                    },
                )
                .await;
        }
    }

    pub(crate) async fn resolve_effective_profile_for_task(
        &self,
        task_id: &str,
    ) -> Result<Option<PermissionProfileRecord>> {
        let Some(task) = self.tasks.get_task(task_id).await? else {
            return Ok(None);
        };
        let Some(agent) = self.agents.get_agent(&task.agent_id).await? else {
            return Ok(None);
        };
        let Some(role) = self.agents.get_role(&agent.role_id).await? else {
            return Ok(None);
        };
        self.resolve_effective_profile(&task, &agent, &role).await
    }

    async fn resolve_effective_profile(
        &self,
        task: &TaskRecord,
        agent: &AgentRecord,
        role: &AgentRoleRecord,
    ) -> Result<Option<PermissionProfileRecord>> {
        let mut profiles = Vec::new();
        let mut role_tool_sets: Vec<Vec<String>> = Vec::new();
        let mut any_explicit_ro = agent
            .config_json
            .get("explicit_read_only")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if let Some(allowed) = &role.allowed_tools {
            role_tool_sets.push(allowed.clone());
        }

        let Some(own_prof) = self
            .permissions
            .load_profile(&agent.permission_profile_id)
            .await?
        else {
            return Ok(None);
        };
        profiles.push(own_prof);

        // Walk ancestor tasks (`E1`: child_profile <= parent_profile across entire lineage).
        let mut cur_parent_id = task.parent_task_id.clone();
        let mut hops = 0usize;
        while let Some(pid) = cur_parent_id {
            hops += 1;
            if hops > 16 {
                return Ok(None);
            }
            let Some(parent_task) = self.tasks.get_task(&pid).await? else {
                return Ok(None);
            };
            let Some(parent_agent) = self.agents.get_agent(&parent_task.agent_id).await? else {
                return Ok(None);
            };
            if parent_agent
                .config_json
                .get("explicit_read_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                any_explicit_ro = true;
            }
            if let Some(parent_role) = self.agents.get_role(&parent_agent.role_id).await?
                && let Some(allowed) = parent_role.allowed_tools
            {
                role_tool_sets.push(allowed);
            }
            let Some(parent_prof) = self
                .permissions
                .load_profile(&parent_agent.permission_profile_id)
                .await?
            else {
                return Ok(None);
            };
            profiles.push(parent_prof);
            cur_parent_id = parent_task.parent_task_id;
        }

        let refs: Vec<&PermissionProfileRecord> = profiles.iter().collect();
        let mut effective = intersect_profiles(&refs, None);
        if let Some(ref mut prof) = effective {
            for tool_set in role_tool_sets {
                *prof = restrict_profile_to_tools(prof.clone(), &tool_set);
            }
            if any_explicit_ro {
                let ro_tools: Vec<String> = self
                    .tools_registry
                    .list_all(Some(true))
                    .await?
                    .into_iter()
                    .filter(|t| t.is_read_only)
                    .map(|t| t.name)
                    .collect();
                *prof = restrict_profile_to_tools(prof.clone(), &ro_tools);
            }
        }
        Ok(effective)
    }

    async fn fail_task(
        &self,
        task_id: &str,
        correlation_id: &str,
        code: &str,
        message: &str,
    ) -> Result<()> {
        self.tool_executor.cleanup_for_task(task_id).await;
        self.context.unload_task_skills(task_id).await;
        let _ = self.db_cancel_approvals(task_id).await;
        let scrubbed = self.redactor.redact_str(message);
        let err_json = serde_json::json!({
            "code": code,
            "message": scrubbed,
        });
        let _ = self
            .tasks
            .transition_status(
                task_id,
                TaskStatus::Failed,
                "task.failed",
                err_json.clone(),
                correlation_id,
                None,
                None,
                Some(&err_json),
            )
            .await?;
        if let Ok(Some(t)) = self.tasks.get_task(task_id).await {
            self.record_terminal_error(
                task_id,
                &t.agent_id,
                t.session_id.as_deref(),
                correlation_id,
                code,
                &scrubbed,
            )
            .await;
        }
        warn!(task_id = %task_id, code = %code, "task marked FAILED");
        Ok(())
    }

    async fn record_terminal_error(
        &self,
        task_id: &str,
        agent_id: &str,
        session_id: Option<&str>,
        correlation_id: &str,
        code: &str,
        message: &str,
    ) {
        if let Some(ref tracker) = self.errors {
            let (category, subcategory, severity) = classify_error_code(code, message);
            let _ = tracker
                .record(RecordErrorInput {
                    category,
                    subcategory: subcategory.to_string(),
                    error_code: code.to_string(),
                    severity,
                    message: message.to_string(),
                    recovery_action: RecoveryAction::Failed,
                    task_id: Some(task_id.to_string()),
                    agent_id: Some(agent_id.to_string()),
                    session_id: session_id.map(str::to_string),
                    provider_id: None,
                    model_id: None,
                    tool_name: None,
                    correlation_id: Some(correlation_id.to_string()),
                    causation_id: None,
                    context_json: serde_json::json!({ "terminal": true }),
                })
                .await;
        }
    }

    async fn lookup_session_tts_request(
        &self,
        session_id: &str,
    ) -> Option<(Option<String>, Option<String>, Option<String>)> {
        let msgs = self.history.list_uncompacted(session_id, None).await.ok()?;
        let user_msg = msgs
            .into_iter()
            .rev()
            .find(|m| m.role == MessageRole::User)?;
        let meta = user_msg.metadata_json?;
        let tts = meta.get("tts")?;
        if tts.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
            return None;
        }
        Some((
            tts.get("voice")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            tts.get("format")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            tts.get("model_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        ))
    }

    async fn cancel_in_loop(&self, task: &TaskRecord) {
        self.tool_executor.cleanup_for_task(&task.id).await;
        self.context.unload_task_skills(&task.id).await;
        let _ = self.db_cancel_approvals(&task.id).await;
        if let Ok(Some(cur)) = self.tasks.get_task(&task.id).await
            && cur.status.is_terminal()
        {
            return;
        }
        let _ = self
            .tasks
            .transition_status(
                &task.id,
                TaskStatus::Cancelled,
                "task.cancelled",
                serde_json::json!({ "reason": "cancelled" }),
                &task.correlation_id,
                None,
                None,
                None,
            )
            .await;
    }
}

async fn recv_loop_interrupt(
    steer_rx: &mut tokio::sync::mpsc::Receiver<SteeringSignal>,
) -> Option<SteeringSignal> {
    loop {
        match steer_rx.recv().await {
            Some(SteeringSignal::Clarify(_)) => continue,
            other => return other,
        }
    }
}

fn find_unanswered_ask_user_call_id(messages: &[ProviderMessage]) -> Option<String> {
    let answered_ids: std::collections::HashSet<&str> = messages
        .iter()
        .filter(|m| m.role == MessageRole::Tool)
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    for msg in messages.iter().rev() {
        if msg.role == MessageRole::Assistant {
            for tc in msg.tool_calls.iter().rev() {
                if tc.name == "ask_user" && !answered_ids.contains(tc.id.as_str()) {
                    return Some(tc.id.clone());
                }
            }
        }
    }
    None
}
