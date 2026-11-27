use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, ok_json, ok_paged_json};
use crate::core::error::CraftoriaError;
use crate::core::types::RiskTier;
use crate::security::audit::AuditEntry;
use crate::security::auth::AuthPrincipal;
use crate::tools::{
    CreateMcpServerInput, CustomToolHandler, RegisterToolExtendedInput, ToolDiscoveryFilter,
    ToolExecutionFilter, UpdateMcpServerInput, UpdateToolInput, filter_tool_definitions,
    parse_and_validate_custom_handler,
};

async fn require_scope(
    state: &AppState,
    user: &AuthPrincipal,
    required_scope: &str,
    target_resource: &str,
    ctx: &RequestContext,
) -> std::result::Result<(), Response> {
    if user.has_scope(required_scope) {
        return Ok(());
    }
    let _ = state
        .audit
        .record(AuditEntry {
            actor_type: "user".to_string(),
            actor_id: Some(user.user_id.clone()),
            action: "api.scope_denied".to_string(),
            target_resource: target_resource.to_string(),
            outcome: "deny".to_string(),
            metadata: serde_json::json!({
                "required_scope": required_scope,
                "request_id": ctx.request_id,
            }),
            correlation_id: Some(ctx.request_id.clone()),
        })
        .await;
    Err(api_err(
        state,
        CraftoriaError::forbidden(
            "INSUFFICIENT_SCOPE",
            format!("caller lacks required scope '{required_scope}'"),
        ),
        &ctx.request_id,
    ))
}

#[derive(Deserialize)]
pub struct ListToolsQuery {
    pub enabled: Option<bool>,
    pub agent_id: Option<String>,
    pub q: Option<String>,
    pub category: Option<String>,
    pub source_type: Option<String>,
    pub tag: Option<String>,
}

pub async fn list_tools(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(query): Query<ListToolsQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tools:read", "tools", &ctx).await {
        return resp;
    }

    let filter = ToolDiscoveryFilter {
        query: query.q.clone(),
        category: query.category.clone(),
        source_type: query.source_type.clone(),
        tag: query.tag.clone(),
    };

    if let Some(agent_id) = &query.agent_id {
        let agent = match state.agents.get_agent(agent_id).await {
            Ok(Some(a)) => a,
            Ok(None) => {
                return api_err(
                    &state,
                    CraftoriaError::not_found("AGENT_NOT_FOUND", "agent not found"),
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
            .discover_filtered(profile.as_ref(), &filter)
            .await
        {
            Ok(tools) => return ok_json(tools, ctx.request_id).into_response(),
            Err(e) => return api_err(&state, e, &ctx.request_id),
        }
    }

    match state.tools_registry.list_all(query.enabled).await {
        Ok(tools) => {
            let filtered = filter_tool_definitions(tools, &filter);
            ok_json(filtered, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

#[derive(Deserialize)]
pub struct RegisterToolBody {
    pub name: String,
    pub description: String,
    pub schema_json: serde_json::Value,
    #[serde(default)]
    pub risk_tier: Option<RiskTier>,
    #[serde(default)]
    pub is_read_only: Option<bool>,
    #[serde(default)]
    pub is_untrusted_output: Option<bool>,
    #[serde(default)]
    pub config_json: Option<serde_json::Value>,
}

pub async fn register_tool(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<RegisterToolBody>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tools:write", "tools", &ctx).await {
        return resp;
    }

    let mut config_json = body
        .config_json
        .unwrap_or_else(|| serde_json::json!({}));
    if !config_json.is_object() {
        return api_err(
            &state,
            CraftoriaError::validation("INVALID_TOOL_CONFIG", "config_json must be a JSON object"),
            &ctx.request_id,
        );
    }

    let handler_spec = match parse_and_validate_custom_handler(&config_json) {
        Ok(spec) => spec,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };

    if let Some(ro) = body.is_read_only {
        config_json["read_only"] = serde_json::Value::Bool(ro);
    } else if config_json.get("read_only").is_none() {
        config_json["read_only"] = serde_json::Value::Bool(false);
    }
    if let Some(uo) = body.is_untrusted_output {
        config_json["untrusted_output"] = serde_json::Value::Bool(uo);
    } else if config_json.get("untrusted_output").is_none() {
        // HTTP handlers default untrusted_output=true (`I10`), command handlers default false unless declared.
        let default_untrusted = matches!(
            handler_spec,
            Some(crate::tools::CustomHandlerSpec::Http { .. })
        );
        config_json["untrusted_output"] = serde_json::Value::Bool(default_untrusted);
    }
    if config_json.get("category").is_none() {
        config_json["category"] = serde_json::Value::String("custom".to_string());
    }

    let risk_tier = body.risk_tier.unwrap_or(RiskTier::High);
    let runtime_handler: Option<Arc<dyn crate::tools::ToolHandler>> =
        handler_spec.map(|spec| {
            Arc::new(CustomToolHandler {
                name: body.name.trim().to_string(),
                spec,
                processes: state.process_manager.clone(),
                ssrf: state.ssrf_policy.clone(),
                secrets: state.secrets.clone(),
                redactor: state.redactor.clone(),
                default_timeout_secs: state.config.runtime.tool_timeout_secs,
            }) as Arc<dyn crate::tools::ToolHandler>
        });

    let input = RegisterToolExtendedInput {
        name: body.name,
        source_type: "custom".to_string(),
        description: body.description,
        schema_json: body.schema_json,
        risk_tier,
        config_json,
        mcp_server_id: None,
        plugin_id: None,
        enabled: true,
    };

    match state
        .tools_registry
        .register_tool_extended(input, runtime_handler)
        .await
    {
        Ok(tool) => {
            let _ = state
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user.user_id),
                    action: "tool.registered".to_string(),
                    target_resource: format!("tool:{}", tool.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "tool_id": tool.id,
                        "source_type": tool.source_type,
                        "risk_tier": tool.risk_tier.as_str(),
                    }),
                    correlation_id: Some(ctx.request_id.clone()),
                })
                .await;
            (StatusCode::CREATED, ok_json(tool, ctx.request_id)).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_tool(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateToolInput>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "tools:write", &format!("tool:{id}"), &ctx).await
    {
        return resp;
    }

    let parsed_custom_handler = if let Some(ref cfg) = body.config_json {
        if !cfg.is_object() {
            return api_err(
                &state,
                CraftoriaError::validation(
                    "INVALID_TOOL_CONFIG",
                    "config_json must be a JSON object",
                ),
                &ctx.request_id,
            );
        }
        match parse_and_validate_custom_handler(cfg) {
            Ok(h) => h,
            Err(e) => return api_err(&state, e, &ctx.request_id),
        }
    } else {
        None
    };

    match state
        .tools_registry
        .update_tool(&id, &user.user_id, &ctx.request_id, &state.audit, body)
        .await
    {
        Ok(updated) => {
            if updated.source_type == "custom"
                && updated.enabled
                && let Some(spec) = parsed_custom_handler.or_else(|| {
                    parse_and_validate_custom_handler(&updated.config_json)
                        .ok()
                        .flatten()
                })
            {
                if let Err(e) = state.tools_registry.register_external_handler(
                    &updated.source_type,
                    Arc::new(CustomToolHandler {
                        name: updated.name.clone(),
                        spec,
                        processes: state.process_manager.clone(),
                        ssrf: state.ssrf_policy.clone(),
                        secrets: state.secrets.clone(),
                        redactor: state.redactor.clone(),
                        default_timeout_secs: state.config.runtime.tool_timeout_secs,
                    }),
                ) {
                    return api_err(&state, e, &ctx.request_id);
                }
            }
            ok_json(updated, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

// ============================================================================
// MCP Server Management (`D7`)
// ============================================================================

pub async fn list_mcp_servers(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tools:read", "mcp_servers", &ctx).await {
        return resp;
    }

    match state.mcp_manager.list_servers().await {
        Ok(servers) => ok_json(servers, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn create_mcp_server(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<CreateMcpServerInput>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tools:write", "mcp_servers", &ctx).await {
        return resp;
    }

    match state
        .mcp_manager
        .create_server(&user.user_id, &ctx.request_id, body)
        .await
    {
        Ok(server) => (StatusCode::CREATED, ok_json(server, ctx.request_id)).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

pub async fn update_mcp_server(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    Json(body): Json<UpdateMcpServerInput>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tools:write",
        &format!("mcp_server:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }

    match state
        .mcp_manager
        .update_server(&id, &user.user_id, &ctx.request_id, body)
        .await
    {
        Ok(server) => ok_json(server, ctx.request_id).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

// ============================================================================
// Process Management (`D4`)
// ============================================================================

#[derive(Deserialize)]
pub struct ListProcessesQuery {
    pub task_id: Option<String>,
    #[serde(default)]
    pub include_finished: Option<bool>,
}

pub async fn list_processes(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListProcessesQuery>,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "tools:read", "processes", &ctx).await {
        return resp;
    }
    let list = state
        .process_manager
        .list(q.task_id.as_deref(), None, q.include_finished.unwrap_or(true))
        .await;
    ok_json(list, ctx.request_id).into_response()
}

#[derive(Deserialize, Default)]
pub struct KillProcessBody {
    #[serde(default)]
    pub force: bool,
}

pub async fn kill_process(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Path(id): Path<String>,
    body: Option<Json<KillProcessBody>>,
) -> Response {
    if let Err(resp) = require_scope(
        &state,
        &user,
        "tools:write",
        &format!("process:{id}"),
        &ctx,
    )
    .await
    {
        return resp;
    }
    let force = body.map(|b| b.force).unwrap_or(false);
    match state.process_manager.kill_process(&id, force).await {
        Ok(snap) => {
            let _ = state
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(user.user_id),
                    action: "process.killed".to_string(),
                    target_resource: format!("process:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "force": force, "task_id": snap.task_id }),
                    correlation_id: Some(ctx.request_id.clone()),
                })
                .await;
            ok_json(snap, ctx.request_id).into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}

// ============================================================================
// Execution Logs (`D11`)
// ============================================================================

#[derive(Deserialize)]
pub struct ListExecutionsQuery {
    pub task_id: Option<String>,
    pub agent_id: Option<String>,
    pub tool_id: Option<String>,
    pub status: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

pub async fn list_tool_executions(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Query(q): Query<ListExecutionsQuery>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "observability:read", "tool_executions", &ctx).await
    {
        return resp;
    }

    let filter = ToolExecutionFilter {
        task_id: q.task_id,
        agent_id: q.agent_id,
        tool_id: q.tool_id,
        status: q.status,
        cursor: q.cursor,
        limit: q.limit.unwrap_or(50),
    };

    match state.execution_logs.list(filter).await {
        Ok(page) => ok_paged_json(page.items, ctx.request_id, page.next_cursor).into_response(),
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
}
