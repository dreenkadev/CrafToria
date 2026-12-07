use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{
    AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::api::workspaces::{lookup_idempotency, store_idempotency};
use crate::core::error::CraftoriaError;
use crate::workspace::{CreateArtifactInput, sha256_hex};

#[derive(Deserialize)]
pub struct ListArtifactsQuery {
    pub task_id: Option<String>,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct CreateArtifactBody {
    pub filename: Option<String>,
    pub content: Option<String>,
    pub source_workspace_path: Option<String>,
    pub mime_type: Option<String>,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
}

pub async fn list_artifacts(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListArtifactsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "artifacts:read", "artifacts", &ctx).await {
        return resp;
    }
    match state
        .artifacts
        .list_artifacts(
            q.task_id.as_deref(),
            q.workspace_id.as_deref(),
            q.session_id.as_deref(),
            q.cursor.as_deref(),
            q.limit.unwrap_or(50),
        )
        .await
    {
        Ok((items, next_cursor)) => {
            ok_paged_json(items, ctx.request_id, next_cursor).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_artifact(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateArtifactBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "artifacts:write", "artifacts", &ctx).await {
        return resp;
    }

    let req_hash = sha256_hex(
        serde_json::json!({
            "filename": body.filename,
            "content": body.content,
            "source_workspace_path": body.source_workspace_path,
            "mime_type": body.mime_type,
            "task_id": body.task_id,
            "session_id": body.session_id,
            "workspace_id": body.workspace_id,
        })
        .to_string()
        .as_bytes(),
    );
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some(cached) =
            lookup_idempotency(&state, "artifacts:create", idem_key, &req_hash).await
    {
        return cached;
    }

    let res = match (body.content, body.source_workspace_path) {
        (Some(text), None) => {
            let Some(filename) = body
                .filename
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return api_err(
                    &state,
                    CraftoriaError::validation("INVALID_ARTIFACT", "filename is required"),
                    &ctx.request_id,
                );
            };
            state
                .artifacts
                .create_artifact(CreateArtifactInput {
                    task_id: body.task_id,
                    session_id: body.session_id,
                    workspace_id: body.workspace_id,
                    filename: filename.to_string(),
                    mime_type: body.mime_type,
                    content_bytes: text.into_bytes(),
                    title: body.title,
                    description: body.description,
                    correlation_id: ctx.correlation_id.clone(),
                })
                .await
        }
        (None, Some(src_rel)) => {
            if let Err(resp) = require_scope(
                &state,
                &user,
                "workspaces:read",
                "artifacts:source_workspace",
                &ctx,
            )
            .await
            {
                return resp;
            }
            let Some(ws_id) = body.workspace_id.as_deref() else {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "INVALID_ARTIFACT",
                        "workspace_id is required with source_workspace_path",
                    ),
                    &ctx.request_id,
                );
            };
            state
                .artifacts
                .create_from_workspace_file(crate::workspace::CreateWorkspaceArtifactInput {
                    workspace_id: ws_id.to_string(),
                    rel_path: src_rel,
                    filename_override: body.filename,
                    mime_type: body.mime_type,
                    task_id: body.task_id,
                    session_id: body.session_id,
                    title: body.title,
                    description: body.description,
                    correlation_id: ctx.correlation_id.clone(),
                })
                .await
        }
        (Some(_), Some(_)) => Err(CraftoriaError::validation(
            "INVALID_ARTIFACT",
            "specify either 'content' or 'source_workspace_path', not both",
        )),
        (None, None) => Err(CraftoriaError::validation(
            "INVALID_ARTIFACT",
            "artifact creation requires either 'content' or 'source_workspace_path'",
        )),
    };

    match res {
        Ok(record) => {
            let payload = serde_json::json!({
                "data": record,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                store_idempotency(
                    &state,
                    "artifacts:create",
                    idem_key,
                    &req_hash,
                    StatusCode::CREATED,
                    &payload,
                )
                .await;
            }
            (StatusCode::CREATED, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_artifact(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "artifacts:read",
        &format!("artifact:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.artifacts.get_artifact(&id).await {
        Ok(record) => ok_json(record, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn download_artifact(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "artifacts:read",
        &format!("artifact:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.artifacts.load_for_download(&id).await {
        Ok(dl) => {
            let mut resp = Response::new(Body::from(dl.bytes));
            *resp.status_mut() = StatusCode::OK;
            let content_type = HeaderValue::from_str(&dl.record.mime_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
            let disp = format!("attachment; filename=\"{}\"", dl.safe_disposition_filename);
            let content_disp = HeaderValue::from_str(&disp).unwrap_or_else(|_| {
                HeaderValue::from_static("attachment; filename=\"artifact.bin\"")
            });
            resp.headers_mut().insert(CONTENT_TYPE, content_type);
            resp.headers_mut().insert(CONTENT_DISPOSITION, content_disp);
            resp
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_artifact(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "artifacts:write",
        &format!("artifact:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .artifacts
        .delete_artifact(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
