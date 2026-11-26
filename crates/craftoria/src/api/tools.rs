use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sqlx::Row;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json};
use crate::core::types::RiskTier;
use crate::tools::{RegisterToolInput, ToolExecutionRecord};

#[derive(Deserialize)]
pub struct ListToolsQuery {
    pub enabled: Option<bool>,
    pub agent_id: Option<String>,
    pub q: Option<String>,
}

pub async fn list_tools(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Query(query): Query<ListToolsQuery>,
) -> Response {
    if let Some(agent_id) = &query.agent_id {
        let agent = match state.agents.get_agent(agent_id).await {
            Ok(Some(a)) => a,
            Ok(None) => {
                return api_err(
                    &state,
                    crate::core::CraftoriaError::not_found("AGENT_NOT_FOUND", "agent not found"),
                    &ctx.request_id,
                );
            }
            Err(e) => return api_err(&state, e, &ctx.request_id),
        };
        let profile = match state
            .permissions
            .load_profile(&agent.permission_profile_id)
            .await
        {
            Ok(p) => p,
            Err(e) => return api_err(&state, e, &ctx.request_id),
        };
        match state
            .tools_registry
            .discover_for_profile(profile.as_ref(), query.q.as_deref())
            .await
        {
            Ok(tools) => return ok_json(tools, ctx.request_id).into_response(),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        }
    }

    match state.tools_registry.list_all(query.enabled).await {
        Ok(tools) => ok_json(tools, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct RegisterToolBody {
    pub name: String,
    pub description: String,
    pub schema_json: serde_json::Value,
    pub risk_tier: RiskTier,
    #[serde(default)]
    pub is_read_only: bool,
    #[serde(default)]
    pub is_untrusted_output: bool,
}

pub async fn register_tool(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<RegisterToolBody>,
) -> Response {
    let input = RegisterToolInput {
        name: body.name,
        source_type: "custom".to_string(),
        description: body.description,
        schema_json: body.schema_json,
        risk_tier: body.risk_tier,
        is_read_only: body.is_read_only,
        is_untrusted_output: body.is_untrusted_output,
    };

    match state.tools_registry.register_tool(input, None).await {
        Ok(tool) => (StatusCode::CREATED, ok_json(tool, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct ListExecutionsQuery {
    pub task_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_tool_executions(
    State(state): State<Arc<AppState>>,
    AuthUser(_user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListExecutionsQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(50).clamp(1, 200) as i64;
    let res = sqlx::query(
        r#"
        SELECT id, task_id, agent_id, tool_id, args_redacted_json, output_redacted,
               error_text, status, duration_ms, correlation_id, created_at
        FROM tool_executions
        WHERE (? IS NULL OR task_id = ?)
          AND (? IS NULL OR status = ?)
        ORDER BY created_at DESC
        LIMIT ?
        "#,
    )
    .bind(&q.task_id)
    .bind(&q.task_id)
    .bind(&q.status)
    .bind(&q.status)
    .bind(limit)
    .fetch_all(state.db.read_pool())
    .await;

    match res {
        Ok(rows) => {
            let items: Vec<ToolExecutionRecord> = rows
                .into_iter()
                .map(|r| {
                    let args_str: String = r.get("args_redacted_json");
                    ToolExecutionRecord {
                        id: r.get("id"),
                        task_id: r.get("task_id"),
                        agent_id: r.get("agent_id"),
                        tool_id: r.get("tool_id"),
                        args_redacted_json: serde_json::from_str(&args_str).unwrap_or_default(),
                        output_redacted: r.get("output_redacted"),
                        error_text: r.get("error_text"),
                        status: r.get("status"),
                        duration_ms: r.get("duration_ms"),
                        correlation_id: r.get("correlation_id"),
                        created_at: r.get("created_at"),
                    }
                })
                .collect();
            ok_json(items, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e.into(), &ctx.request_id),
    }
}
