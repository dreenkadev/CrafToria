use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use sqlx::Row;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;
use crate::workspace::{
    CreateWorkspaceInput, PatchInput, StructuredFilePatch, UpdateWorkspaceInput, sha256_hex,
};

#[derive(Deserialize)]
pub struct ListFilesQuery {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
    pub max_entries: Option<usize>,
}

#[derive(Deserialize)]
pub struct ReadFileQuery {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

#[derive(Deserialize)]
pub struct WriteFileBody {
    pub path: String,
    pub content: String,
    pub expected_sha256: Option<String>,
}

#[derive(Deserialize)]
pub struct PatchBody {
    pub path: Option<String>,
    pub patch: Option<String>,
    pub files: Option<Vec<StructuredFilePatch>>,
}

#[derive(Deserialize)]
pub struct GitDiffQuery {
    #[serde(default)]
    pub staged: bool,
    pub path: Option<String>,
}

#[derive(Deserialize)]
pub struct GitLogQuery {
    pub limit: Option<usize>,
    pub branch: Option<String>,
    pub path: Option<String>,
}

#[derive(Deserialize)]
pub struct ListCheckpointsQuery {
    pub limit: Option<usize>,
}

#[derive(Default, Deserialize)]
pub struct RollbackBody {
    #[serde(default)]
    pub force: bool,
}

fn deserialize_field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<T>, CraftoriaError> {
    match map.get(key) {
        None => Ok(None),
        Some(v) => serde_json::from_value::<T>(v.clone())
            .map(Some)
            .map_err(|e| CraftoriaError::validation("INVALID_FIELD", format!("{key}: {e}"))),
    }
}

fn deserialize_nullable_field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<Option<T>>, CraftoriaError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => serde_json::from_value::<T>(v.clone())
            .map(|parsed| Some(Some(parsed)))
            .map_err(|e| CraftoriaError::validation("INVALID_FIELD", format!("{key}: {e}"))),
    }
}

pub async fn list_workspaces(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "workspaces:read", "workspaces", &ctx).await {
        return resp;
    }
    match state.workspaces_svc.list_workspaces().await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_workspace(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateWorkspaceInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "workspaces:write", "workspaces", &ctx).await {
        return resp;
    }

    let req_hash = sha256_hex(
        serde_json::json!({
            "name": body.name,
            "root_path": body.root_path,
            "description": body.description,
            "default_profile_id": body.default_profile_id,
        })
        .to_string()
        .as_bytes(),
    );

    if let Some(idem_key) = &ctx.idempotency_key
        && let Some(cached) =
            lookup_idempotency(&state, "workspaces:create", idem_key, &req_hash).await
    {
        return cached;
    }

    match state
        .workspaces_svc
        .create_workspace(body, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(ws) => {
            let payload = serde_json::json!({
                "data": ws,
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": crate::core::ids::now_utc_iso(),
                }
            });
            if let Some(idem_key) = &ctx.idempotency_key {
                store_idempotency(
                    &state,
                    "workspaces:create",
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

pub async fn get_workspace(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.workspaces_svc.get_workspace(&id).await {
        Ok(ws) => ok_json(ws, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_workspace(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(raw): Json<Value>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:write",
        &format!("workspace:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    let Some(map) = raw.as_object() else {
        return api_err(
            &state,
            CraftoriaError::validation("INVALID_BODY", "request body must be a JSON object"),
            &ctx.request_id,
        );
    };

    let input = match (
        deserialize_field::<String>(map, "name"),
        deserialize_field::<String>(map, "root_path"),
        deserialize_nullable_field::<String>(map, "description"),
        deserialize_nullable_field::<String>(map, "default_profile_id"),
    ) {
        (Ok(name), Ok(root_path), Ok(description), Ok(default_profile_id)) => {
            UpdateWorkspaceInput {
                name,
                root_path,
                description,
                default_profile_id,
            }
        }
        (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            return api_err(&state, e, &ctx.request_id);
        }
    };

    match state
        .workspaces_svc
        .update_workspace(&id, input, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(ws) => ok_json(ws, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn delete_workspace(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:write",
        &format!("workspace:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .workspaces_svc
        .delete_workspace(&id, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn list_workspace_files(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ListFilesQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:files"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .workspaces_svc
        .list_files(&id, &q.path, q.recursive, q.max_entries.unwrap_or(500))
        .await
    {
        Ok(entries) => ok_json(entries, ctx.request_id).into_response(),
        Err(e) => {
            record_boundary_audit_if_forbidden(&state, &user.user_id, &id, &q.path, &e, &ctx).await;
            api_err(&state, e, &ctx.request_id)
        }
    }
}

pub async fn read_workspace_file_content(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ReadFileQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:files"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .workspaces_svc
        .read_file_content(&id, &q.path, q.start_line, q.end_line)
        .await
    {
        Ok(file) => ok_json(file, ctx.request_id).into_response(),
        Err(e) => {
            record_boundary_audit_if_forbidden(&state, &user.user_id, &id, &q.path, &e, &ctx).await;
            api_err(&state, e, &ctx.request_id)
        }
    }
}

pub async fn write_workspace_file_content(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<WriteFileBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:write",
        &format!("workspace:{id}:files"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .workspaces_svc
        .write_file_content(
            &id,
            &body.path,
            &body.content,
            body.expected_sha256.as_deref(),
            &user.user_id,
            &ctx.correlation_id,
        )
        .await
    {
        Ok(outcome) => ok_json(outcome, ctx.request_id).into_response(),
        Err(e) => {
            record_boundary_audit_if_forbidden(&state, &user.user_id, &id, &body.path, &e, &ctx)
                .await;
            api_err(&state, e, &ctx.request_id)
        }
    }
}

pub async fn preview_workspace_patch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:patches"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let patch_path_hint = body.path.clone().unwrap_or_else(|| "patch".to_string());
    let input = match parse_patch_body(body) {
        Ok(i) => i,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    match state.patches.preview_patch(&id, input).await {
        Ok(preview) => ok_json(preview, ctx.request_id).into_response(),
        Err(e) => {
            record_boundary_audit_if_forbidden(
                &state,
                &user.user_id,
                &id,
                &patch_path_hint,
                &e,
                &ctx,
            )
            .await;
            api_err(&state, e, &ctx.request_id)
        }
    }
}

pub async fn apply_workspace_patch(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<PatchBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:write",
        &format!("workspace:{id}:patches"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let patch_path_hint = body.path.clone().unwrap_or_else(|| "patch".to_string());
    let input = match parse_patch_body(body) {
        Ok(i) => i,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    match state
        .patches
        .apply_patch(&id, None, input, &ctx.correlation_id)
        .await
    {
        Ok(outcome) => ok_json(outcome, ctx.request_id).into_response(),
        Err(e) => {
            record_boundary_audit_if_forbidden(
                &state,
                &user.user_id,
                &id,
                &patch_path_hint,
                &e,
                &ctx,
            )
            .await;
            api_err(&state, e, &ctx.request_id)
        }
    }
}

pub async fn git_workspace_status(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:git"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.git.status(&id, "api_git", &user.user_id).await {
        Ok(st) => ok_json(st, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn git_workspace_diff(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<GitDiffQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:git"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let paths: Vec<String> = q.path.into_iter().collect();
    match state
        .git
        .diff(&id, "api_git", &user.user_id, q.staged, &paths)
        .await
    {
        Ok(diff) => ok_json(
            serde_json::json!({ "staged": q.staged, "diff": diff }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn git_workspace_log(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<GitLogQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:git"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .git
        .log(
            &id,
            "api_git",
            &user.user_id,
            q.limit.unwrap_or(20),
            q.branch.as_deref(),
            q.path.as_deref(),
        )
        .await
    {
        Ok(entries) => ok_json(entries, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn list_workspace_checkpoints(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Query(q): Query<ListCheckpointsQuery>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("workspace:{id}:checkpoints"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .checkpoints
        .list_for_workspace(&id, q.limit.unwrap_or(50))
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn preview_checkpoint_rollback(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:read",
        &format!("checkpoint:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state.checkpoints.preview_rollback(&id).await {
        Ok(preview) => ok_json(preview, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn rollback_checkpoint(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    body: Option<Json<RollbackBody>>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "workspaces:write",
        &format!("checkpoint:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let force = body.map(|b| b.0.force).unwrap_or(false);
    match state
        .checkpoints
        .rollback(&id, force, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(outcome) => ok_json(outcome, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

fn parse_patch_body(body: PatchBody) -> crate::core::error::Result<PatchInput> {
    match (body.patch, body.files) {
        (Some(patch), None) => Ok(PatchInput::Unified {
            patch,
            fallback_path: body.path,
        }),
        (None, Some(files)) => Ok(PatchInput::Structured { files }),
        (Some(_), Some(_)) => Err(CraftoriaError::validation(
            "INVALID_PATCH",
            "specify either 'patch' or 'files', not both",
        )),
        (None, None) => Err(CraftoriaError::validation(
            "INVALID_PATCH",
            "patch request requires either 'patch' or 'files'",
        )),
    }
}

async fn record_boundary_audit_if_forbidden(
    state: &AppState,
    user_id: &str,
    workspace_id: &str,
    rel_path: &str,
    err: &CraftoriaError,
    ctx: &RequestContext,
) {
    if matches!(err, CraftoriaError::Forbidden { .. }) {
        let _ = state
            .audit
            .record(crate::security::AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(user_id.to_string()),
                action: "security_policy_violation".to_string(),
                target_resource: format!("workspace:{workspace_id}:{rel_path}"),
                outcome: "deny".to_string(),
                metadata: serde_json::json!({
                    "code": err.error_code(),
                    "reason": err.client_message(),
                }),
                correlation_id: Some(ctx.correlation_id.clone()),
            })
            .await;
    }
}

pub(crate) async fn lookup_idempotency(
    state: &AppState,
    scope: &str,
    key: &str,
    request_hash: &str,
) -> Option<Response> {
    let row = sqlx::query(
        "SELECT request_hash, status_code, response_json FROM workspace_idempotency_records WHERE scope = ? AND idempotency_key = ?",
    )
    .bind(scope)
    .bind(key)
    .fetch_optional(state.db.read_pool())
    .await
    .ok()??;

    let stored_hash: String = row.get("request_hash");
    if stored_hash != request_hash {
        return Some(api_err(
            state,
            CraftoriaError::conflict(
                "IDEMPOTENCY_CONFLICT",
                "Idempotency-Key reused with different request payload",
            ),
            "idempotency",
        ));
    }

    let status_u16 = row.get::<i64, _>("status_code") as u16;
    let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::OK);
    let body_str: String = row.get("response_json");
    let body_json: Value = serde_json::from_str(&body_str).unwrap_or(Value::Null);
    Some((status, Json(body_json)).into_response())
}

pub(crate) async fn store_idempotency(
    state: &AppState,
    scope: &str,
    key: &str,
    request_hash: &str,
    status: StatusCode,
    response_json: &Value,
) {
    let Ok(mut tx) = state.db.begin_write().await else {
        return;
    };
    let resp_str = serde_json::to_string(response_json).unwrap_or_else(|_| "{}".to_string());
    let _ = sqlx::query(
        r#"
        INSERT OR IGNORE INTO workspace_idempotency_records (
            scope, idempotency_key, request_hash, status_code, response_json
        ) VALUES (?, ?, ?, ?, ?)
        "#,
    )
    .bind(scope)
    .bind(key)
    .bind(request_hash)
    .bind(status.as_u16() as i64)
    .bind(resp_str)
    .execute(&mut *tx)
    .await;
    let _ = tx.commit().await;
}
