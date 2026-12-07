use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::now_utc_iso;
use crate::skills::{
    InstallSkillInput, SkillApprovalStatus, SkillDiscoveryQuery, SkillRecord, SkillResourceEntry,
    SkillResourceFileInput, SkillSourceType, SkillValidationStatus, UpdateSkillInput,
};

#[derive(Serialize)]
struct SkillListItemDto {
    #[serde(flatten)]
    skill: SkillRecord,
    category: Option<String>,
    tags: Vec<String>,
    relevance_score: f64,
}

#[derive(Serialize)]
struct SkillDetailDto {
    #[serde(flatten)]
    skill: SkillRecord,
    content_markdown: Option<String>,
    resources: Vec<SkillResourceEntry>,
}

const ALLOWED_SKILL_QUERY_KEYS: &[&str] = &[
    "enabled",
    "validation_status",
    "approval_status",
    "source_type",
    "q",
    "category",
    "tag",
    "required_tool",
    "agent_id",
    "limit",
];

fn parse_bool_filter(raw: &str, key: &str) -> Result<bool, CraftoriaError> {
    match raw.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(CraftoriaError::bad_request(
            "INVALID_QUERY_PARAM",
            format!("query parameter '{key}' has invalid boolean value '{other}'"),
        )),
    }
}

/// `GET /api/v1/skills` — List, search, and filter installed/custom/proposed skills (`C4`, `C5`, `M1`).
pub async fn list_skills(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Query(raw_params): Query<BTreeMap<String, String>>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "skills:read", "skills", &ctx).await {
        return resp;
    }

    for k in raw_params.keys() {
        if !ALLOWED_SKILL_QUERY_KEYS.contains(&k.as_str()) {
            return api_err(
                &state,
                CraftoriaError::bad_request(
                    "UNKNOWN_QUERY_PARAM",
                    format!("unsupported query parameter '{k}'"),
                ),
                &ctx.request_id,
            );
        }
    }

    let enabled = match raw_params.get("enabled") {
        Some(v) => match parse_bool_filter(v, "enabled") {
            Ok(b) => Some(b),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        },
        None => None,
    };

    let validation_status = match raw_params.get("validation_status") {
        Some(v) => match SkillValidationStatus::from_str(v) {
            Ok(s) => Some(s),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        },
        None => None,
    };

    let approval_status = match raw_params.get("approval_status") {
        Some(v) => match SkillApprovalStatus::from_str(v) {
            Ok(s) => Some(s),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        },
        None => None,
    };

    let source_type = match raw_params.get("source_type") {
        Some(v) => match SkillSourceType::from_str(v) {
            Ok(s) => Some(s),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        },
        None => None,
    };

    let limit = match raw_params.get("limit") {
        Some(v) => match v.parse::<usize>() {
            Ok(n) if (1..=100).contains(&n) => n,
            _ => {
                return api_err(
                    &state,
                    CraftoriaError::bad_request(
                        "INVALID_LIMIT",
                        "query parameter 'limit' must be between 1 and 100",
                    ),
                    &ctx.request_id,
                );
            }
        },
        None => 50,
    };

    let query = SkillDiscoveryQuery {
        q: raw_params.get("q").cloned(),
        enabled,
        validation_status,
        approval_status,
        source_type,
        category: raw_params.get("category").cloned(),
        tag: raw_params.get("tag").cloned(),
        required_tool: raw_params.get("required_tool").cloned(),
        agent_id: raw_params.get("agent_id").cloned(),
        limit,
    };

    match state.skills.list_and_search(query).await {
        Ok(hits) => {
            let items: Vec<SkillListItemDto> = hits
                .into_iter()
                .map(|h| SkillListItemDto {
                    skill: h.skill,
                    category: h.summary.category,
                    tags: h.summary.tags,
                    relevance_score: h.relevance_score,
                })
                .collect();
            ok_json(items, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/skills/{id}` — Inspect skill metadata, validation findings, resources, and `SKILL.md` (`C5`).
pub async fn get_skill(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "skills:read",
        &format!("skill:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    match state.skills.get_skill_details(&id).await {
        Ok(details) => ok_json(
            SkillDetailDto {
                skill: details.skill,
                content_markdown: details.content_markdown,
                resources: details.resources,
            },
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct CreateSkillBody {
    pub name: Option<String>,
    pub source_type: SkillSourceType,
    pub content_markdown: String,
    #[serde(default)]
    pub resources: Vec<SkillResourceFileInput>,
    pub task_id: Option<String>,
}

/// `POST /api/v1/skills` — Install or create a custom/imported/self-learned `SKILL.md` (`C1`, `C5`, `C6`).
pub async fn create_skill(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateSkillBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &principal, "skills:write", "skills", &ctx).await {
        return resp;
    }

    let input = InstallSkillInput {
        name: body.name,
        source_type: body.source_type,
        content_markdown: body.content_markdown,
        resources: body.resources,
        task_id: body.task_id,
    };

    match state
        .skills
        .install_skill(
            "user",
            Some(&principal.user_id),
            input,
            ctx.idempotency_key.as_deref(),
            &ctx.correlation_id,
        )
        .await
    {
        Ok(outcome) => {
            let status = if outcome.created {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            let payload = serde_json::json!({
                "data": {
                    "id": outcome.skill.id,
                    "name": outcome.skill.name,
                    "version": outcome.skill.version,
                    "description": outcome.skill.description,
                    "source_type": outcome.skill.source_type,
                    "validation_status": outcome.skill.validation_status,
                    "approval_status": outcome.skill.approval_status,
                    "enabled": outcome.skill.enabled,
                    "requires_approval": outcome.report.requires_approval,
                    "highest_risk_tier": outcome.report.highest_risk_tier,
                    "approval_id": outcome.approval_id,
                    "metadata_json": outcome.skill.metadata_json,
                },
                "meta": {
                    "request_id": ctx.request_id,
                    "timestamp": now_utc_iso(),
                }
            });
            (status, Json(payload)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct UpdateSkillBody {
    pub enabled: Option<bool>,
    pub content_markdown: Option<String>,
    pub approval_status: Option<SkillApprovalStatus>,
    #[serde(default)]
    pub confirm_permissions: bool,
}

/// `PATCH /api/v1/skills/{id}` — Enable, disable, or update a validated skill (`C5`, `C6`).
pub async fn update_skill(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateSkillBody>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "skills:write",
        &format!("skill:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    if (body.approval_status == Some(crate::skills::SkillApprovalStatus::Approved)
        || body.confirm_permissions)
        && let Err(resp) = require_scope(
            &state,
            &principal,
            "approvals:decide",
            &format!("skill:{id}:approve"),
            &ctx,
        )
        .await
    {
        return resp;
    }

    match state
        .skills
        .update_skill(
            &principal.user_id,
            &id,
            UpdateSkillInput {
                enabled: body.enabled,
                content_markdown: body.content_markdown,
                approval_status: body.approval_status,
                confirm_permissions: body.confirm_permissions,
            },
            &ctx.correlation_id,
        )
        .await
    {
        Ok(skill) => ok_json(skill, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `POST /api/v1/skills/{id}/validate` — Re-run `C6` validation on an installed skill.
pub async fn validate_skill(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "skills:write",
        &format!("skill:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .skills
        .revalidate_skill(&principal.user_id, &id, &ctx.correlation_id)
        .await
    {
        Ok((skill, report)) => ok_json(
            serde_json::json!({
                "id": skill.id,
                "name": skill.name,
                "validation_status": report.validation_status,
                "valid": report.valid,
                "requires_approval": report.requires_approval,
                "highest_risk_tier": report.highest_risk_tier,
                "errors": report.errors,
                "warnings": report.warnings,
                "findings": report.findings,
                "missing_tools": report.missing_tools,
                "prohibited_tools": report.prohibited_tools,
                "high_risk_tools": report.high_risk_tools,
                "high_risk_permissions": report.high_risk_permissions,
            }),
            ctx.request_id,
        )
        .into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `DELETE /api/v1/skills/{id}` — Remove a non-builtin skill (`C5`).
pub async fn delete_skill(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &principal,
        "skills:write",
        &format!("skill:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    match state
        .skills
        .delete_skill(&principal.user_id, &id, &ctx.correlation_id)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

/// `GET /api/v1/skills/learning-patterns` — List M1 detected workflow pattern observations.
pub async fn list_learning_patterns(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &principal, "skills:read", "skills:learning", &ctx).await
    {
        return resp;
    }
    match state.self_learning.list_observations(100).await {
        Ok(items) => ok_json(items, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
