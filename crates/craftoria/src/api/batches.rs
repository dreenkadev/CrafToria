use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::{BatchStatus, CreateBatchInput, ListBatchesFilter};
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;

#[derive(Deserialize)]
pub struct ListBatchesQuery {
    pub status: Option<String>,
    pub limit: Option<i64>,
}

pub async fn list_batches(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListBatchesQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:read", "batches", &ctx).await {
        return resp;
    }
    let parsed_status = match q.status {
        Some(ref s) => match BatchStatus::parse(s) {
            Some(st) => Some(st),
            None => {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "INVALID_BATCH_STATUS",
                        format!("invalid batch status '{s}'"),
                    ),
                    &ctx.request_id,
                );
            }
        },
        None => None,
    };
    match state
        .batches
        .list_batches(&ListBatchesFilter {
            status: parsed_status,
            limit: q.limit,
        })
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_batch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    ApiJson(body): ApiJson<CreateBatchInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tasks:write", "batches", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("batches", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    match state
        .batches
        .create_and_start_batch(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(batch) => {
            let env = ok_json(&batch, &ctx.request_id).0;
            let val = serde_json::to_value(env).unwrap_or(serde_json::Value::Null);
            if let Some(idem_key) = &ctx.idempotency_key {
                state
                    .idempotency
                    .insert("batches", idem_key, StatusCode::ACCEPTED, val.clone());
            }
            (StatusCode::ACCEPTED, Json(val)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_batch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:read", &format!("batch:{id}"), &ctx).await
    {
        return resp;
    }
    match state.batches.get_batch(&id, true).await {
        Ok(batch) => ok_json(batch, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn cancel_batch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("batch:{id}"), &ctx).await
    {
        return resp;
    }
    match state.batches.cancel_batch(&id, &ctx.correlation_id).await {
        Ok(batch) => ok_json(batch, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn resume_batch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tasks:write", &format!("batch:{id}"), &ctx).await
    {
        return resp;
    }
    match state.batches.resume_batch(&id, &ctx.correlation_id).await {
        Ok(batch) => ok_json(batch, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
