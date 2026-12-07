use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sqlx::Row;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::DefaultRiskPolicy;
use crate::security::approvals::ApprovalDecision;
use crate::security::audit::AuditEntry;
use crate::security::permissions::{PermissionProfileRecord, PermissionRules};

#[derive(Deserialize)]
pub struct ListApprovalsQuery {
    pub status: Option<String>,
    pub task_id: Option<String>,
}

pub async fn list_approvals(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListApprovalsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "approvals:read", "approvals", &ctx).await {
        return resp;
    }
    match state
        .approvals
        .list(q.status.as_deref(), q.task_id.as_deref())
        .await
    {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct DecideBody {
    pub decision: ApprovalDecision,
    pub note: Option<String>,
}

pub async fn decide_approval(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<DecideBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "approvals:decide",
        &format!("approval:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .approvals
        .decide(
            &id,
            body.decision,
            body.note.as_deref(),
            &principal.user_id,
            &ctx.correlation_id,
        )
        .await
    {
        Ok(record) => ok_json(record, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn list_permission_profiles(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "permissions:read",
        "permission_profiles",
        &ctx,
    )
    .await
    {
        return resp;
    }
    let res = sqlx::query(
        "SELECT id, name, description, rules_json, default_risk_policy, is_builtin FROM permission_profiles ORDER BY is_builtin DESC, name ASC",
    )
    .fetch_all(state.db.read_pool())
    .await;

    match res {
        Ok(rows) => {
            let items: Vec<PermissionProfileRecord> = rows
                .into_iter()
                .filter_map(|r| {
                    let rules: PermissionRules =
                        serde_json::from_str(&r.get::<String, _>("rules_json")).ok()?;
                    let pol =
                        DefaultRiskPolicy::from_db(&r.get::<String, _>("default_risk_policy"))?;
                    Some(PermissionProfileRecord {
                        id: r.get("id"),
                        name: r.get("name"),
                        description: r.get("description"),
                        rules,
                        default_risk_policy: pol,
                        is_builtin: r.get::<i64, _>("is_builtin") == 1,
                    })
                })
                .collect();
            ok_json(items, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e.into(), &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct CreateProfileBody {
    pub name: String,
    pub description: Option<String>,
    pub rules_json: PermissionRules,
    pub default_risk_policy: DefaultRiskPolicy,
}

pub async fn create_permission_profile(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateProfileBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "permissions:write",
        "permission_profiles",
        &ctx,
    )
    .await
    {
        return resp;
    }
    if body.name.trim().is_empty() {
        return api_err(
            &state,
            CraftoriaError::validation("INVALID_PROFILE_NAME", "profile name cannot be empty"),
            &ctx.request_id,
        );
    }

    let id = format!("prof_{}", new_id());
    let now = now_utc_iso();
    let rules_str = match serde_json::to_string(&body.rules_json) {
        Ok(s) => s,
        Err(e) => {
            return api_err(
                &state,
                CraftoriaError::validation("INVALID_RULES_JSON", e.to_string()),
                &ctx.request_id,
            );
        }
    };

    let mut tx = match state.db.begin_write().await {
        Ok(tx) => tx,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    let res = sqlx::query(
        r#"
        INSERT INTO permission_profiles (
            id, name, description, rules_json, default_risk_policy, is_builtin, created_at, updated_at
        ) VALUES (?, ?, ?, ?, ?, 0, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(&rules_str)
    .bind(body.default_risk_policy.as_str())
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await;

    if let Err(sqlx::Error::Database(db_err)) = &res
        && db_err.message().contains("UNIQUE")
    {
        return api_err(
            &state,
            CraftoriaError::conflict("PROFILE_NAME_CONFLICT", "permission profile already exists"),
            &ctx.request_id,
        );
    }
    if let Err(e) = res {
        return api_err(&state, e.into(), &ctx.request_id);
    }

    if let Err(e) = state
        .audit
        .record_in_tx(
            &mut tx,
            AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(principal.user_id),
                action: "permission_profile_created".to_string(),
                target_resource: format!("permission_profile:{id}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({ "name": body.name }),
                correlation_id: Some(ctx.correlation_id.clone()),
            },
        )
        .await
    {
        return api_err(&state, e, &ctx.request_id);
    }

    if let Err(e) = tx.commit().await {
        return api_err(&state, e, &ctx.request_id);
    }

    (
        StatusCode::CREATED,
        ok_json(
            PermissionProfileRecord {
                id,
                name: body.name,
                description: body.description,
                rules: body.rules_json,
                default_risk_policy: body.default_risk_policy,
                is_builtin: false,
            },
            ctx.request_id,
        ),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct AuditQuery {
    pub action: Option<String>,
    pub outcome: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_audit_logs(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<AuditQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "audit:read", "audit_logs", &ctx).await {
        return resp;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200) as i64;
    let res = sqlx::query(
        r#"
        SELECT id, actor_type, actor_id, action, target_resource, outcome,
               metadata_redacted_json, correlation_id, created_at
        FROM audit_logs
        WHERE (? IS NULL OR action = ?)
          AND (? IS NULL OR outcome = ?)
        ORDER BY created_at DESC
        LIMIT ?
        "#,
    )
    .bind(&q.action)
    .bind(&q.action)
    .bind(&q.outcome)
    .bind(&q.outcome)
    .bind(limit)
    .fetch_all(state.db.read_pool())
    .await;

    match res {
        Ok(rows) => {
            let items: Vec<serde_json::Value> = rows
                .into_iter()
                .map(|r| {
                    let meta_str: String = r.get("metadata_redacted_json");
                    serde_json::json!({
                        "id": r.get::<String, _>("id"),
                        "actor_type": r.get::<String, _>("actor_type"),
                        "actor_id": r.get::<Option<String>, _>("actor_id"),
                        "action": r.get::<String, _>("action"),
                        "target_resource": r.get::<String, _>("target_resource"),
                        "outcome": r.get::<String, _>("outcome"),
                        "metadata": serde_json::from_str::<serde_json::Value>(&meta_str).unwrap_or_default(),
                        "correlation_id": r.get::<Option<String>, _>("correlation_id"),
                        "created_at": r.get::<String, _>("created_at"),
                    })
                })
                .collect();
            ok_json(items, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e.into(), &ctx.request_id),
    }
}
