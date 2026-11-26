use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::domain::ExecutionPlan;
use crate::agent::runtime::{PlanningMode, SubmitTaskInput};
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json};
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
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListTasksQuery>,
) -> Response {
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
    pub planning_mode: PlanningMode,
    pub plan: Option<ExecutionPlan>,
    pub max_iterations: Option<u32>,
}

pub async fn create_task(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateTaskBody>,
) -> Response {
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("tasks", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let input = SubmitTaskInput {
        agent_id: body.agent_id,
        session_id: body.session_id,
        workspace_id: body.workspace_id,
        goal_id: body.goal_id,
        prompt: body.prompt,
        file_refs: body.file_refs,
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
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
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
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    match state.runtime.cancel_task(&id, &ctx.correlation_id).await {
        Ok(task) => ok_json(task, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn pause_task(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    match state.runtime.pause_task(&id, &ctx.correlation_id).await {
        Ok(task) => ok_json(task, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn resume_task(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    match state.runtime.resume_task(&id, &ctx.correlation_id).await {
        Ok(task) => (StatusCode::ACCEPTED, ok_json(task, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn retry_task(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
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
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<TaskEventsQuery>,
) -> Response {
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
