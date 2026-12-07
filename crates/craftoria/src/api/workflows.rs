use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::AppState;
use crate::agent::{CreateWorkflowInput, UpdateWorkflowInput};
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};

pub async fn list_workflows(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "workflows:read", "workflows", &ctx).await {
        return resp;
    }
    match state.workflows.list_workflows().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_workflow(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreateWorkflowInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "workflows:write", "workflows", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("workflows", idem_key)
    {
        return (status, Json(cached)).into_response();
    }
    match state
        .workflows
        .create_workflow(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(wf) => {
            let env = ok_json(&wf, &ctx.request_id).0;
            let val = serde_json::to_value(env).unwrap_or(Value::Null);
            if let Some(idem_key) = &ctx.idempotency_key {
                state
                    .idempotency
                    .insert("workflows", idem_key, StatusCode::CREATED, val.clone());
            }
            (StatusCode::CREATED, Json(val)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_workflow(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workflows:read",
        &format!("workflow:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.workflows.get_workflow(&id).await {
        Ok(wf) => ok_json(wf, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_workflow(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateWorkflowInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workflows:write",
        &format!("workflow:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .workflows
        .update_workflow(&id, body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(wf) => ok_json(wf, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize, Default)]
pub struct ExecuteWorkflowBody {
    #[serde(default)]
    pub inputs: Value,
}

pub async fn execute_workflow(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    raw_body: Bytes,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workflows:write",
        &format!("workflow:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state
            .idempotency
            .get(&format!("workflow_exec:{id}"), idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let body: ExecuteWorkflowBody = if raw_body.trim_ascii().is_empty() {
        ExecuteWorkflowBody::default()
    } else {
        match serde_json::from_slice(&raw_body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    &state,
                    crate::core::error::CraftoriaError::bad_request(
                        "INVALID_JSON",
                        format!("invalid request body: {e}"),
                    ),
                    &ctx.request_id,
                );
            }
        }
    };
    let inputs = if body.inputs.is_null() {
        serde_json::json!({})
    } else {
        body.inputs
    };

    match state
        .workflows
        .execute_workflow(&id, "manual", inputs, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(run) => {
            let env = ok_json(
                serde_json::json!({
                    "workflow_run_id": run.id,
                    "workflow_id": run.workflow_id,
                    "status": run.status,
                    "correlation_id": run.correlation_id,
                    "step_states": run.step_states_json,
                }),
                &ctx.request_id,
            )
            .0;
            let val = serde_json::to_value(env).unwrap_or(Value::Null);
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    &format!("workflow_exec:{id}"),
                    idem_key,
                    StatusCode::ACCEPTED,
                    val.clone(),
                );
            }
            (StatusCode::ACCEPTED, Json(val)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListRunsQuery {
    pub workflow_id: Option<String>,
}

pub async fn list_workflow_runs(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListRunsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "workflows:read", "workflow_runs", &ctx).await {
        return resp;
    }
    match state.workflows.list_runs(q.workflow_id.as_deref()).await {
        Ok(runs) => ok_json(runs, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_workflow_run(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workflows:read",
        &format!("workflow_run:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.workflows.get_run(&id).await {
        Ok(run) => ok_json(run, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn cancel_workflow_run(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workflows:write",
        &format!("workflow_run:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.workflows.cancel_run(&id, &ctx.correlation_id).await {
        Ok(run) => ok_json(run, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
