use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::domain::ExecutionPlan;
use crate::agent::runtime::{PlanningMode, SubmitTaskInput};
use crate::agent::{DelegateSubagentInput, PartialFailurePolicy, SendAgentMessageInput};
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::contracts::format_file_reference_spec;
use crate::core::ids::now_utc_iso;
use crate::core::types::TaskStatus;

#[derive(Deserialize)]
pub struct ListTasksQuery {
    pub status: Option<TaskStatus>,
    pub agent_id: Option<String>,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_tasks(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListTasksQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", "tasks", &ctx).await {
        return resp;
    }
    match state
        .runtime
        .tasks()
        .list_tasks(
            q.status,
            q.agent_id.as_deref(),
            q.workspace_id.as_deref(),
            q.session_id.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct FileRefSpecBody {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

#[derive(Deserialize)]
pub struct CreateTaskBody {
    pub agent_id: String,
    pub prompt: String,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub goal_id: Option<String>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub file_refs: Vec<String>,
    #[serde(default)]
    pub file_ref_specs: Vec<FileRefSpecBody>,
    #[serde(default)]
    pub planning_mode: PlanningMode,
    pub plan: Option<ExecutionPlan>,
    pub max_iterations: Option<u32>,
}

pub async fn create_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateTaskBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:write", "tasks", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("tasks", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let mut combined_refs = body.file_refs;
    for spec in body.file_ref_specs {
        match format_file_reference_spec(&spec.path, spec.start_line, spec.end_line) {
            Ok(formatted) => combined_refs.push(formatted),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        }
    }

    let input = SubmitTaskInput {
        agent_id: body.agent_id,
        session_id: body.session_id,
        workspace_id: body.workspace_id,
        goal_id: body.goal_id,
        prompt: body.prompt,
        file_refs: combined_refs,
        attachments: Vec::new(),
        explicit_model_id: body.model_id,
        planning_mode: body.planning_mode,
        initial_plan: body.plan,
        max_iterations: body.max_iterations,
        correlation_id: ctx.correlation_id.clone(),
        is_subagent: false,
    };

    match state.runtime.submit_task(input).await {
        Ok(task) => {
            let payload = serde_json::json!({
                "data": task,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state
                    .idempotency
                    .insert("tasks", idem_key, StatusCode::ACCEPTED, payload.clone());
            }
            (StatusCode::ACCEPTED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state.runtime.tasks().get_task(&id).await {
        Ok(Some(task)) => ok_json(task, ctx.request_id).into_response(),
        Ok(None) => api_err(
            &state,
            crate::core::CraftoriaError::not_found("TASK_NOT_FOUND", "task not found"),
            &ctx.request_id,
        ),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn cancel_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state.runtime.cancel_task(&id, &ctx.correlation_id).await {
        Ok(task) => ok_json(task, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn pause_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state.runtime.pause_task(&id, &ctx.correlation_id).await {
        Ok(task) => ok_json(task, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn resume_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state.runtime.resume_task(&id, &ctx.correlation_id).await {
        Ok(task) => (StatusCode::ACCEPTED, ok_json(task, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn retry_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state.runtime.retry_task(&id, &ctx.correlation_id).await {
        Ok(task) => (StatusCode::ACCEPTED, ok_json(task, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct TaskEventsQuery {
    pub after_seq: Option<i64>,
    pub limit: Option<usize>,
}

pub async fn list_task_events(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<TaskEventsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", &format!("task:{id}"), &ctx).await
    {
        return resp;
    }
    match state
        .runtime
        .tasks()
        .list_task_events(&id, q.after_seq, q.limit.unwrap_or(200))
        .await
    {
        Ok(events) => ok_json(events, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListSubagentsQuery {
    pub recursive: Option<bool>,
}

/// List subagent runs spawned by a task (`E9`, `GET /api/v1/tasks/{id}/subagents`).
pub async fn list_subagents(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ListSubagentsQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tasks:read",
        &format!("task:{id}:subagents"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .orchestrator
        .list_subagents(&id, q.recursive.unwrap_or(false))
        .await
    {
        Ok((runs, rollup)) => Json(serde_json::json!({
            "data": runs,
            "meta": {
                "request_id": ctx.request_id,
                "timestamp": now_utc_iso(),
                "usage_rollup": rollup,
            }
        }))
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct DelegateTaskBody {
    pub role_id: String,
    pub brief: String,
    pub workspace_id: Option<String>,
    pub permission_profile_id: Option<String>,
    pub model_id: Option<String>,
    pub max_iterations: Option<u32>,
    pub read_only: Option<bool>,
    #[serde(default)]
    pub file_scope: Vec<String>,
}

/// Explicitly delegate a scoped subagent run under an active task (`E1`, `POST /api/v1/tasks/{id}/delegate`).
pub async fn delegate_task(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<DelegateTaskBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tasks:write",
        &format!("task:{id}:delegate"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let idem_scope = format!("delegate:{id}");
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get(&idem_scope, idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let input = DelegateSubagentInput {
        parent_task_id: id,
        role_id: body.role_id,
        brief: body.brief,
        workspace_id: body.workspace_id,
        permission_profile_id: body.permission_profile_id,
        explicit_model_id: body.model_id,
        max_iterations: body.max_iterations,
        correlation_id: ctx.correlation_id.clone(),
        read_only: body.read_only,
        file_scope: body.file_scope,
    };

    match state.orchestrator.delegate(input).await {
        Ok(spawned) => {
            let payload = serde_json::json!({
                "data": spawned,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    &idem_scope,
                    idem_key,
                    StatusCode::ACCEPTED,
                    payload.clone(),
                );
            }
            (StatusCode::ACCEPTED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// List mediated parent-child inter-agent messages for a task (`E6`, `GET /api/v1/tasks/{id}/messages`).
pub async fn list_task_agent_messages(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tasks:read",
        &format!("task:{id}:messages"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.orchestrator.list_messages_for_task(&id).await {
        Ok(messages) => ok_json(messages, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct SendSubagentMessageBody {
    pub message_type: Option<String>,
    pub content: String,
    pub causation_id: Option<String>,
    #[serde(default)]
    pub is_untrusted: bool,
}

/// Send an authenticated backend-mediated message between parent and child subagent run (`E6`).
pub async fn send_subagent_message(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path((id, run_id)): Path<(String, String)>,
    Json(body): Json<SendSubagentMessageBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tasks:write",
        &format!("subagent:{run_id}:message"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    let input = SendAgentMessageInput {
        caller_task_id: id,
        target_run_id: run_id,
        message_type: body.message_type.unwrap_or_else(|| "brief".to_string()),
        content: body.content,
        causation_id: body.causation_id,
        is_untrusted: body.is_untrusted,
    };

    match state.orchestrator.send_message(input).await {
        Ok(msg) => (StatusCode::CREATED, ok_json(msg, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct AggregateSubagentsBody {
    pub run_ids: Option<Vec<String>>,
    pub partial_failure_policy: Option<PartialFailurePolicy>,
    pub token_budget: Option<usize>,
}

/// Aggregate and synthesize completed and failed subagent outputs (`E8`).
pub async fn aggregate_task_subagents(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<AggregateSubagentsBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tasks:write",
        &format!("task:{id}:aggregate"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    match state
        .orchestrator
        .aggregate_results(
            &id,
            body.run_ids.as_deref(),
            body.partial_failure_policy.unwrap_or_default(),
            body.token_budget,
        )
        .await
    {
        Ok(res) => ok_json(res, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
