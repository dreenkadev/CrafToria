use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::AppState;
use crate::api::extractors::{ApiJson, AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::new_id;
use crate::security::audit::AuditEntry;
use crate::storage::{BackupScope, BackupService, RestoreScopeTargets};

pub async fn list_backups(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "backups:read", "backups", &ctx).await {
        return resp;
    }
    match BackupService::list_records(&state.db).await {
        Ok(records) => ok_json(records, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize, Default)]
pub struct CreateBackupBody {
    #[serde(default)]
    pub label: Option<String>,
}

pub async fn create_backup(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    raw_body: Bytes,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "backups:write", "backups", &ctx).await {
        return resp;
    }
    if let Some(idem_key) = &ctx.idempotency_key
        && let Some((status, cached)) = state.idempotency.get("backups", idem_key)
    {
        return (status, Json(cached)).into_response();
    }

    let body: CreateBackupBody = if raw_body.trim_ascii().is_empty() {
        CreateBackupBody::default()
    } else {
        match serde_json::from_slice(&raw_body) {
            Ok(v) => v,
            Err(e) => {
                return api_err(
                    &state,
                    CraftoriaError::bad_request(
                        "INVALID_JSON",
                        format!("invalid request body: {e}"),
                    ),
                    &ctx.request_id,
                );
            }
        }
    };
    let label = body
        .label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let backups_dir = resolve_backups_dir(&state);
    let file_name = format!("craftoria-backup-{}.tar", new_id());
    let output_path = backups_dir.join(file_name);

    let workspaces = collect_workspace_roots(&state).await;
    let cfg_snap = state
        .config_store
        .build_public_config_snapshot(&state.config)
        .await
        .ok();
    let scope = BackupScope {
        label,
        workspaces,
        artifacts_dir: Some(state.config.effective_artifacts_dir()),
        skills_dir: Some(state.config.effective_skills_dir()),
        config_snapshot: cfg_snap,
        redactor: Some(state.redactor.clone()),
    };

    match BackupService::create_full_backup(&state.db, &output_path, true, &scope).await {
        Ok(summary) => {
            let _ = state
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user.user_id.clone()),
                    action: "backup.created".to_string(),
                    target_resource: format!("backup:{}", summary.id),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "checksum_sha256": summary.checksum_sha256,
                        "components": summary.manifest.components,
                        "includes_secrets_encrypted": false,
                    }),
                    correlation_id: Some(ctx.correlation_id.clone()),
                })
                .await;

            let env = ok_json(&summary, &ctx.request_id).0;
            let val = serde_json::to_value(env).unwrap_or(Value::Null);
            if let Some(idem_key) = &ctx.idempotency_key {
                state
                    .idempotency
                    .insert("backups", idem_key, StatusCode::ACCEPTED, val.clone());
            }
            (StatusCode::ACCEPTED, Json(val)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct RestoreBackupBody {
    #[serde(default)]
    pub confirm: bool,
}

pub async fn restore_backup(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<RestoreBackupBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "backups:admin",
        &format!("backup:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if !body.confirm {
        return api_err(
            &state,
            CraftoriaError::validation_field(
                "RESTORE_CONFIRMATION_REQUIRED",
                "confirm",
                "restore requires explicit confirm=true",
                "Restore requires explicit confirmation.",
            ),
            &ctx.request_id,
        );
    }

    let record = match BackupService::get_record(&state.db, &id).await {
        Ok(r) => r,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    let current_schema_version: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version), 1) FROM _sqlx_migrations WHERE success = 1",
    )
    .fetch_one(state.db.read_pool())
    .await
    .unwrap_or(14);

    let target_db_path = state.config.database.path.clone();
    let db_str = target_db_path.to_string_lossy();
    if db_str == ":memory:" || db_str.contains("mode=memory") {
        return api_err(
            &state,
            CraftoriaError::validation(
                "INMEMORY_RESTORE_UNSUPPORTED",
                "live restore requires file-backed SQLite database path",
            ),
            &ctx.request_id,
        );
    }

    let targets = RestoreScopeTargets {
        workspaces: collect_workspace_roots(&state).await,
        artifacts_dir: Some(state.config.effective_artifacts_dir()),
        skills_dir: Some(state.config.effective_skills_dir()),
    };

    match BackupService::restore_live_backup(
        &state.db,
        &PathBuf::from(&record.archive_path),
        &target_db_path,
        &targets,
        Some(current_schema_version),
        Some(&record.checksum_sha256),
    )
    .await
    {
        Ok(summary) => {
            let _ = BackupService::mark_status(&state.db, &id, "restored").await;
            let _ = state
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user.user_id.clone()),
                    action: "backup.restored".to_string(),
                    target_resource: format!("backup:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "checksum_sha256": summary.checksum_sha256,
                        "schema_version": summary.manifest.schema_version,
                    }),
                    correlation_id: Some(ctx.correlation_id.clone()),
                })
                .await;

            let env = ok_json(
                serde_json::json!({
                    "backup_id": id,
                    "status": "restored",
                    "checksum_sha256": summary.checksum_sha256,
                    "components": summary.manifest.components,
                }),
                &ctx.request_id,
            );
            (StatusCode::ACCEPTED, env).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

fn resolve_backups_dir(state: &AppState) -> PathBuf {
    match state.config.database.path.parent() {
        Some(p) if !p.as_os_str().is_empty() && !p.to_string_lossy().contains(":memory:") => {
            p.join("backups")
        }
        _ => state.config.effective_artifacts_dir().join("backups"),
    }
}

async fn collect_workspace_roots(state: &AppState) -> Vec<(String, PathBuf)> {
    match state.workspaces_svc.list_workspaces().await {
        Ok(list) => list
            .into_iter()
            .map(|w| (w.id, PathBuf::from(w.root_path)))
            .collect(),
        Err(_) => Vec::new(),
    }
}
