use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sqlx::Row;

use crate::AppState;
use crate::api::extractors::{
    ApiJson, AuthUser, RequestContext, api_err, ok_json, ok_paged_json, require_scope,
};
use crate::core::error::CraftoriaError;
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::DefaultRiskPolicy;
use crate::security::approvals::ApprovalDecision;
use crate::security::audit::AuditEntry;
use crate::security::permissions::{
    PermissionProfileRecord, PermissionRules, validate_permission_rules,
};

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
        Ok(record) => {
            if record.action_type == "tool_call" {
                let _ = state
                    .runtime
                    .resume_post_restart_decided_task(
                        &record.task_id,
                        &record.status,
                        &ctx.correlation_id,
                    )
                    .await;
            }
            ok_json(record, ctx.request_id).into_response()
        }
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
    if let Err(e) = validate_permission_rules(&body.rules_json) {
        return api_err(&state, e, &ctx.request_id);
    }

    let clean_name = body.name.trim().to_string();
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
    .bind(&clean_name)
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
                metadata: serde_json::json!({
                    "name": clean_name,
                    "default_risk_policy": body.default_risk_policy.as_str(),
                }),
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
                name: clean_name,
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

pub async fn get_permission_profile(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "permissions:read",
        &format!("permission_profile:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    let row = match sqlx::query(
        "SELECT id, name, description, rules_json, default_risk_policy, is_builtin FROM permission_profiles WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(state.db.read_pool())
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return api_err(
                &state,
                CraftoriaError::not_found(
                    "PROFILE_NOT_FOUND",
                    format!("permission profile '{id}' not found"),
                ),
                &ctx.request_id,
            );
        }
        Err(e) => return api_err(&state, e.into(), &ctx.request_id),
    };

    let Ok(rules) = serde_json::from_str::<PermissionRules>(&row.get::<String, _>("rules_json"))
    else {
        return api_err(
            &state,
            CraftoriaError::Internal("permission profile rules_json is corrupted".into()),
            &ctx.request_id,
        );
    };
    let Some(pol) = DefaultRiskPolicy::from_db(&row.get::<String, _>("default_risk_policy")) else {
        return api_err(
            &state,
            CraftoriaError::Internal("permission profile default_risk_policy is corrupted".into()),
            &ctx.request_id,
        );
    };

    ok_json(
        PermissionProfileRecord {
            id: row.get("id"),
            name: row.get("name"),
            description: row.get("description"),
            rules,
            default_risk_policy: pol,
            is_builtin: row.get::<i64, _>("is_builtin") == 1,
        },
        ctx.request_id,
    )
    .into_response()
}

#[derive(Deserialize)]
pub struct UpdateProfileBody {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub rules_json: Option<PermissionRules>,
    pub default_risk_policy: Option<DefaultRiskPolicy>,
}

pub async fn update_permission_profile(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateProfileBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "permissions:write",
        &format!("permission_profile:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    if let Some(rules) = &body.rules_json
        && let Err(e) = validate_permission_rules(rules)
    {
        return api_err(&state, e, &ctx.request_id);
    }

    let mut tx = match state.db.begin_write().await {
        Ok(tx) => tx,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    let row = match sqlx::query(
        "SELECT id, name, description, rules_json, default_risk_policy, is_builtin FROM permission_profiles WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return api_err(
                &state,
                CraftoriaError::not_found(
                    "PROFILE_NOT_FOUND",
                    format!("permission profile '{id}' not found"),
                ),
                &ctx.request_id,
            );
        }
        Err(e) => return api_err(&state, e.into(), &ctx.request_id),
    };

    if row.get::<i64, _>("is_builtin") == 1 {
        let _ = state
            .audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(principal.user_id),
                    action: "permission_profile_update_denied".to_string(),
                    target_resource: format!("permission_profile:{id}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "reason": "builtin_profile_protected" }),
                    correlation_id: Some(ctx.correlation_id.clone()),
                },
            )
            .await;
        let _ = tx.commit().await;
        return api_err(
            &state,
            CraftoriaError::forbidden(
                "BUILTIN_PROFILE_PROTECTED",
                "built-in permission profiles cannot be modified",
            ),
            &ctx.request_id,
        );
    }

    let next_name = match body.name {
        Some(n) => {
            let trimmed = n.trim().to_string();
            if trimmed.is_empty() {
                return api_err(
                    &state,
                    CraftoriaError::validation(
                        "INVALID_PROFILE_NAME",
                        "profile name cannot be empty",
                    ),
                    &ctx.request_id,
                );
            }
            trimmed
        }
        None => row.get("name"),
    };
    let next_desc: Option<String> = match body.description {
        Some(d) => d,
        None => row.get("description"),
    };
    let next_rules = match body.rules_json {
        Some(r) => r,
        None => {
            serde_json::from_str(&row.get::<String, _>("rules_json")).unwrap_or(PermissionRules {
                allow: vec![],
                deny: vec![],
            })
        }
    };
    let next_pol = body.default_risk_policy.unwrap_or_else(|| {
        DefaultRiskPolicy::from_db(&row.get::<String, _>("default_risk_policy"))
            .unwrap_or(DefaultRiskPolicy::DenyAll)
    });

    let rules_str = match serde_json::to_string(&next_rules) {
        Ok(s) => s,
        Err(e) => {
            return api_err(
                &state,
                CraftoriaError::validation("INVALID_RULES_JSON", e.to_string()),
                &ctx.request_id,
            );
        }
    };
    let now = now_utc_iso();

    let upd = sqlx::query(
        "UPDATE permission_profiles SET name = ?, description = ?, rules_json = ?, default_risk_policy = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&next_name)
    .bind(&next_desc)
    .bind(&rules_str)
    .bind(next_pol.as_str())
    .bind(&now)
    .bind(&id)
    .execute(&mut *tx)
    .await;

    if let Err(sqlx::Error::Database(db_err)) = &upd
        && db_err.message().contains("UNIQUE")
    {
        return api_err(
            &state,
            CraftoriaError::conflict(
                "PROFILE_NAME_CONFLICT",
                "permission profile name already exists",
            ),
            &ctx.request_id,
        );
    }
    if let Err(e) = upd {
        return api_err(&state, e.into(), &ctx.request_id);
    }

    if let Err(e) = state
        .audit
        .record_in_tx(
            &mut tx,
            AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(principal.user_id),
                action: "permission_profile_updated".to_string(),
                target_resource: format!("permission_profile:{id}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({
                    "name": next_name,
                    "default_risk_policy": next_pol.as_str(),
                }),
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

    ok_json(
        PermissionProfileRecord {
            id,
            name: next_name,
            description: next_desc,
            rules: next_rules,
            default_risk_policy: next_pol,
            is_builtin: false,
        },
        ctx.request_id,
    )
    .into_response()
}

pub async fn delete_permission_profile(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "permissions:write",
        &format!("permission_profile:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    let mut tx = match state.db.begin_write().await {
        Ok(tx) => tx,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    let row = match sqlx::query("SELECT name, is_builtin FROM permission_profiles WHERE id = ?")
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => {
            return api_err(
                &state,
                CraftoriaError::not_found(
                    "PROFILE_NOT_FOUND",
                    format!("permission profile '{id}' not found"),
                ),
                &ctx.request_id,
            );
        }
        Err(e) => return api_err(&state, e.into(), &ctx.request_id),
    };

    if row.get::<i64, _>("is_builtin") == 1 {
        return api_err(
            &state,
            CraftoriaError::forbidden(
                "BUILTIN_PROFILE_PROTECTED",
                "built-in permission profiles cannot be deleted",
            ),
            &ctx.request_id,
        );
    }

    let del = sqlx::query("DELETE FROM permission_profiles WHERE id = ?")
        .bind(&id)
        .execute(&mut *tx)
        .await;
    if let Err(sqlx::Error::Database(db_err)) = &del
        && db_err.message().contains("FOREIGN KEY")
    {
        return api_err(
            &state,
            CraftoriaError::conflict(
                "PROFILE_IN_USE",
                "permission profile is still assigned to one or more agents or runs",
            ),
            &ctx.request_id,
        );
    }
    if let Err(e) = del {
        return api_err(&state, e.into(), &ctx.request_id);
    }

    if let Err(e) = state
        .audit
        .record_in_tx(
            &mut tx,
            AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(principal.user_id),
                action: "permission_profile_deleted".to_string(),
                target_resource: format!("permission_profile:{id}"),
                outcome: "revoke".to_string(),
                metadata: serde_json::json!({ "name": row.get::<String, _>("name") }),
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

    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
pub struct AuditQuery {
    pub action: Option<String>,
    pub outcome: Option<String>,
    pub actor_type: Option<String>,
    pub actor_id: Option<String>,
    pub correlation_id: Option<String>,
    pub cursor: Option<String>,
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
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let fetch_limit = (limit + 1) as i64;
    let parsed_cursor = match q.cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let Some((ts, id)) = raw.split_once('|') else {
                return api_err(
                    &state,
                    CraftoriaError::validation("INVALID_CURSOR", "malformed audit log cursor"),
                    &ctx.request_id,
                );
            };
            Some((ts.to_string(), id.to_string()))
        }
        None => None,
    };

    let (c_ts, c_id) = match parsed_cursor {
        Some((ts, id)) => (Some(ts), Some(id)),
        None => (None, None),
    };

    let res = sqlx::query(
        r#"
        SELECT id, actor_type, actor_id, action, target_resource, outcome,
               metadata_redacted_json, correlation_id, created_at
        FROM audit_logs
        WHERE (? IS NULL OR action = ?)
          AND (? IS NULL OR outcome = ?)
          AND (? IS NULL OR actor_type = ?)
          AND (? IS NULL OR actor_id = ?)
          AND (? IS NULL OR correlation_id = ?)
          AND (? IS NULL OR (created_at < ? OR (created_at = ? AND id < ?)))
        ORDER BY created_at DESC, id DESC
        LIMIT ?
        "#,
    )
    .bind(&q.action)
    .bind(&q.action)
    .bind(&q.outcome)
    .bind(&q.outcome)
    .bind(&q.actor_type)
    .bind(&q.actor_type)
    .bind(&q.actor_id)
    .bind(&q.actor_id)
    .bind(&q.correlation_id)
    .bind(&q.correlation_id)
    .bind(&c_ts)
    .bind(&c_ts)
    .bind(&c_ts)
    .bind(&c_id)
    .bind(fetch_limit)
    .fetch_all(state.db.read_pool())
    .await;

    match res {
        Ok(rows) => {
            let mut items: Vec<serde_json::Value> = rows
                .into_iter()
                .map(|r| {
                    let meta_str: String = r.get("metadata_redacted_json");
                    let raw_meta = serde_json::from_str::<serde_json::Value>(&meta_str)
                        .unwrap_or_default();
                    let scrubbed_meta = state.redactor.redact_json(&raw_meta);
                    serde_json::json!({
                        "id": r.get::<String, _>("id"),
                        "actor_type": r.get::<String, _>("actor_type"),
                        "actor_id": r.get::<Option<String>, _>("actor_id"),
                        "action": state.redactor.redact_str(&r.get::<String, _>("action")),
                        "target_resource": state.redactor.redact_str(&r.get::<String, _>("target_resource")),
                        "outcome": r.get::<String, _>("outcome"),
                        "metadata": scrubbed_meta,
                        "correlation_id": r.get::<Option<String>, _>("correlation_id"),
                        "created_at": r.get::<String, _>("created_at"),
                    })
                })
                .collect();
            let next_cursor = if items.len() > limit {
                items.truncate(limit);
                items.last().and_then(|last| {
                    let ts = last["created_at"].as_str()?;
                    let id = last["id"].as_str()?;
                    Some(format!("{ts}|{id}"))
                })
            } else {
                None
            };
            ok_paged_json(items, ctx.request_id, next_cursor).into_response()
        }
        Err(e) => api_err(&state, e.into(), &ctx.request_id),
    }
}
