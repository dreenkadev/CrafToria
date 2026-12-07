use std::convert::Infallible;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::stream;
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::storage::{DataExportEntity, DataExportRequest, DataExportService, ExportFormat};

const STREAM_CHUNK_BYTES: usize = 32 * 1024;

#[derive(Deserialize, Default)]
pub struct ExportQueryParams {
    #[serde(default)]
    pub format: Option<ExportFormat>,
    #[serde(default)]
    pub entities: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub limit_per_entity: Option<usize>,
    #[serde(default)]
    pub download: Option<bool>,
}

/// `GET /api/v1/data-exports` — Stream scoped redacted operational records (`M8`).
pub async fn download_data_export(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ExportQueryParams>,
) -> Response {
    let entities = match q.entities {
        Some(ref raw) => raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        None => vec!["all".to_string()],
    };
    let req = DataExportRequest {
        entities,
        format: q.format.unwrap_or(ExportFormat::Json),
        from: q.from,
        to: q.to,
        session_id: q.session_id,
        agent_id: q.agent_id,
        workspace_id: q.workspace_id,
        task_id: q.task_id,
        limit_per_entity: q.limit_per_entity,
    };
    run_data_export(&state, &user, &ctx, req, q.download.unwrap_or(true)).await
}

/// `POST /api/v1/data-exports` — Generate scoped redacted operational data export (`M8`).
pub async fn create_data_export(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ExportQueryParams>,
    ApiJson(body): ApiJson<DataExportRequest>,
) -> Response {
    run_data_export(&state, &user, &ctx, body, q.download.unwrap_or(false)).await
}

async fn run_data_export(
    state: &Arc<AppState>,
    user: &crate::security::auth::AuthPrincipal,
    ctx: &RequestContext,
    req: DataExportRequest,
    as_stream_download: bool,
) -> Response {
    if let Err(resp) = require_scope(state, user, "tasks:read", "data_exports", ctx).await {
        return resp;
    }

    let resolved = match DataExportService::resolve_entities(&req.entities) {
        Ok(list) => list,
        Err(e) => return api_err(state, e, &ctx.request_id),
    };
    if resolved.contains(&DataExportEntity::Messages)
        && let Err(resp) =
            require_scope(state, user, "sessions:read", "data_exports:messages", ctx).await
    {
        return resp;
    }
    if resolved.contains(&DataExportEntity::Memories)
        && let Err(resp) =
            require_scope(state, user, "memories:read", "data_exports:memories", ctx).await
    {
        return resp;
    }
    if resolved.contains(&DataExportEntity::UsageRecords)
        && let Err(resp) = require_scope(
            state,
            user,
            "observability:read",
            "data_exports:usage_records",
            ctx,
        )
        .await
    {
        return resp;
    }
    if resolved.contains(&DataExportEntity::AuditLogs)
        && let Err(resp) =
            require_scope(state, user, "audit:read", "data_exports:audit_logs", ctx).await
    {
        return resp;
    }

    match state
        .data_export
        .export_data(&req, &user.user_id, &ctx.correlation_id)
        .await
    {
        Ok(outcome) => {
            if !as_stream_download {
                return ok_json(outcome, &ctx.request_id).into_response();
            }
            let ext = outcome.format.file_extension();
            let ct = outcome.format.content_type();
            let bytes = outcome.body.into_bytes();
            let chunks: Vec<std::result::Result<Bytes, Infallible>> = bytes
                .chunks(STREAM_CHUNK_BYTES)
                .map(|c| Ok(Bytes::copy_from_slice(c)))
                .collect();
            let body_stream = if chunks.is_empty() {
                Body::from_stream(stream::iter(vec![Ok::<Bytes, Infallible>(Bytes::new())]))
            } else {
                Body::from_stream(stream::iter(chunks))
            };

            let mut resp = Response::new(body_stream);
            *resp.status_mut() = StatusCode::OK;
            let headers = resp.headers_mut();
            if let Ok(val) = HeaderValue::from_str(ct) {
                headers.insert(header::CONTENT_TYPE, val);
            }
            if let Ok(disp) = HeaderValue::from_str(&format!(
                "attachment; filename=\"craftoria-data-export.{ext}\""
            )) {
                headers.insert(header::CONTENT_DISPOSITION, disp);
            }
            resp
        }
        Err(e) => api_err(state, e, &ctx.request_id),
    }
}
