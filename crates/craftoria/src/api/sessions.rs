use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::agent::runtime::{PlanningMode, SteerAction, SubmitSessionMessageInput};
use crate::agent::session::{CreateSessionInput, UpdateSessionInput};
use crate::api::extractors::{
    AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::contracts::format_file_reference_spec;
use crate::core::error::CraftoriaError;
use crate::core::types::SessionStatus;
use crate::providers::MediaAttachment;

#[derive(Deserialize)]
pub struct ListSessionsQuery {
    pub workspace_id: Option<String>,
    pub status: Option<SessionStatus>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_sessions(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListSessionsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "sessions:read", "sessions", &ctx).await {
        return resp;
    }
    match state
        .sessions
        .list(
            q.workspace_id.as_deref(),
            q.status,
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

pub async fn create_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateSessionInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "sessions:write", "sessions", &ctx).await {
        return resp;
    }
    match state.sessions.create(body, &ctx.correlation_id).await {
        Ok(session) => (StatusCode::CREATED, ok_json(session, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn get_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:read",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.get(&id).await {
        Ok(session) => ok_json(session, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateSessionInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.update(&id, body).await {
        Ok(session) => ok_json(session, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.sessions.delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListMessagesQuery {
    pub cursor: Option<i64>,
    pub limit: Option<usize>,
}

pub async fn list_messages(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ListMessagesQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:read",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .history
        .list_messages(&id, q.cursor, q.limit.unwrap_or(50))
        .await
    {
        Ok((items, next_cursor)) => {
            ok_paged_json(items, ctx.request_id, next_cursor.map(|c| c.to_string())).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct AttachmentInput {
    #[serde(rename = "type")]
    pub kind: String,
    pub path: Option<String>,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub mime_type: Option<String>,
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct PostMessageBody {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentInput>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub planning_mode: PlanningMode,
}

pub async fn post_message(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<PostMessageBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get(&format!("msg:{id}"), idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let mut file_refs = Vec::new();
    let mut media = Vec::new();
    for att in body.attachments {
        match att.kind.as_str() {
            "file_ref" => {
                if let Some(p) = att.path {
                    match format_file_reference_spec(&p, att.start_line, att.end_line) {
                        Ok(spec) => file_refs.push(spec),
                        Err(e) => return api_err(&state, e, &ctx.request_id),
                    }
                } else {
                    return api_err(
                        &state,
                        CraftoriaError::validation("INVALID_ATTACHMENT", "file_ref missing path"),
                        &ctx.request_id,
                    );
                }
            }
            "image" | "audio" => {
                media.push(MediaAttachment {
                    attachment_type: att.kind,
                    mime_type: att.mime_type,
                    data_or_url: att.url.or(att.path).unwrap_or_default(),
                });
            }
            other => {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "UNSUPPORTED_ATTACHMENT",
                        format!("unsupported attachment type '{other}'"),
                    ),
                    &ctx.request_id,
                );
            }
        }
    }

    match state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: id.clone(),
            content: body.content,
            file_refs,
            attachments: media,
            explicit_model_id: body.model_id,
            planning_mode: body.planning_mode,
            correlation_id: ctx.correlation_id.clone(),
        })
        .await
    {
        Ok((message_id, task)) => {
            let payload = serde_json::json!({
                "data": {
                    "message_id": message_id,
                    "task_id": task.id,
                    "status": task.status.as_str(),
                },
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                state.idempotency.insert(
                    &format!("msg:{id}"),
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

#[derive(Deserialize)]
pub struct SteerBody {
    pub action: SteerAction,
    pub content: Option<String>,
}

pub async fn steer_session(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<SteerBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "sessions:write",
        &format!("session:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .runtime
        .steer_session(&id, body.action, body.content, &ctx.correlation_id)
        .await
    {
        Ok(task) => ok_json(
            serde_json::json!({
                "session_id": id,
                "task_id": task.id,
                "status": task.status.as_str(),
            }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
