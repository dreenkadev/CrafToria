pub mod agents;
pub mod approvals;
pub mod artifacts;
pub mod auth;
pub mod automation;
pub mod backups;
pub mod batches;
pub mod channels;
pub mod data_exports;
pub mod extractors;
pub mod goals;
pub mod health;
pub mod memory;
pub mod multimodal;
pub mod notifications;
pub mod observability;
pub mod openai_compat;
pub mod plugins;
pub mod providers;
pub mod rate_limit;
pub mod secrets;
pub mod sessions;
pub mod skills;
pub mod system;
pub mod tasks;
pub mod tools;
pub mod web_static;
pub mod workflows;
pub mod workspaces;
pub mod ws;

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE};
use axum::http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::{delete, get, patch, post};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing::{Instrument, info_span};

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, client_key_from_headers};
use crate::core::error::CraftoriaError;
use crate::security::CallerContext;
use crate::security::audit::AuditEntry;

pub use memory::{
    ApiEnvelope, ApiErrorEnvelope, CreateMemoryRequest, MemoryMeta, MemoryResponseDto,
    MemoryRouter, UpdateMemoryRequest,
};

async fn forward_memory_route(
    State(state): State<Arc<AppState>>,
    AuthUser(principal): AuthUser,
    ctx: RequestContext,
    req: axum::extract::Request,
) -> Response<axum::body::Body> {
    let (mut parts, body) = req.into_parts();
    let bytes = match axum::body::to_bytes(body, state.config.server.max_request_body_bytes).await {
        Ok(b) => b,
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "Request body too large").into_response();
        }
    };
    let body_str = match String::from_utf8(bytes.to_vec()) {
        Ok(s) => s,
        Err(_) => {
            return (StatusCode::BAD_REQUEST, "Request body must be valid UTF-8").into_response();
        }
    };

    let user_id = principal.user_id.clone();
    let req_path = parts.uri.path().to_string();
    let req_method = parts.method.to_string();
    let corr_id = ctx.correlation_id.clone();

    let caller = CallerContext::owner(principal.user_id, principal.scopes)
        .with_request_id(ctx.request_id)
        .with_correlation_id(ctx.correlation_id);

    parts.extensions.insert(caller);
    let inner_req = Request::from_parts(parts, body_str);
    let inner_resp = MemoryRouter::new(state.memory.clone())
        .handle_request(inner_req)
        .await;
    if inner_resp.status() == StatusCode::FORBIDDEN {
        let _ = state
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(user_id),
                action: "api.scope_denied".to_string(),
                target_resource: format!("{req_method}:{req_path}"),
                outcome: "deny".to_string(),
                metadata: serde_json::json!({ "subsystem": "memory" }),
                correlation_id: Some(corr_id),
            })
            .await;
    }
    let (resp_parts, resp_body) = inner_resp.into_parts();
    Response::from_parts(resp_parts, axum::body::Body::from(resp_body))
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let body_limit = state.config.server.max_request_body_bytes;
    let allowed_origins: Vec<HeaderValue> = state
        .config
        .server
        .allowed_origins
        .iter()
        .filter_map(|o| o.parse().ok())
        .collect();

    let cors = if allowed_origins.is_empty() {
        CorsLayer::new()
    } else {
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(allowed_origins))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
                Method::OPTIONS,
            ])
            .allow_headers([
                AUTHORIZATION,
                CONTENT_TYPE,
                COOKIE,
                HeaderName::from_static("x-request-id"),
                HeaderName::from_static("x-correlation-id"),
                HeaderName::from_static("idempotency-key"),
            ])
            .allow_credentials(true)
    };

    Router::new()
        // Health & System (`K8`, `L5`, `L6`, `L7`)
        .route("/health", get(health::health_liveness))
        .route("/api/v1/system/status", get(health::system_status))
        .route(
            "/api/v1/system/config",
            get(system::get_system_config).patch(system::patch_system_config),
        )
        .route("/api/v1/export", post(system::export_bundle))
        .route("/api/v1/import", post(system::import_bundle))
        .route("/api/v1/sdk/contracts", get(system::get_sdk_contracts))
        .route("/api/health/details", get(health::system_status))
        .route("/api/v1/health/details", get(health::system_status))
        // Authentication & Device Management (`H10`, `I8`, Group U)
        .route("/api/v1/auth/status", get(auth::auth_status))
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/logout", post(auth::logout))
        .route("/api/v1/auth/me", get(auth::auth_me))
        .route(
            "/api/v1/devices",
            get(auth::list_devices).post(auth::create_device),
        )
        .route(
            "/api/v1/devices/pairing-codes",
            post(auth::create_pairing_code),
        )
        .route("/api/v1/devices/pair", post(auth::redeem_pairing_code))
        .route("/api/v1/devices/{id}/revoke", post(auth::revoke_device))
        // External Channels & Notifications (`H5`–`H9`, Group P)
        .route(
            "/api/v1/channels",
            get(channels::list_channels).post(channels::create_channel),
        )
        .route(
            "/api/v1/channels/{id}",
            get(channels::get_channel)
                .patch(channels::update_channel)
                .delete(channels::delete_channel),
        )
        .route("/api/v1/channels/{id}/test", post(channels::test_channel))
        .route(
            "/api/v1/channels/{id}/send",
            post(channels::send_channel_message),
        )
        .route(
            "/webhooks/channels/{channel_type}/{id}",
            get(channels::channel_webhook_ingress).post(channels::channel_webhook_ingress),
        )
        .route(
            "/api/v1/notifications",
            get(notifications::list_notifications),
        )
        .route(
            "/api/v1/notifications/read-all",
            post(notifications::mark_all_notifications_read),
        )
        .route(
            "/api/v1/notifications/{id}/read",
            post(notifications::mark_notification_read),
        )
        .route(
            "/api/v1/notifications/preferences",
            get(notifications::get_notification_preferences)
                .put(notifications::update_notification_preferences),
        )
        // Agents & Roles (`E4`, `E5`)
        .route(
            "/api/v1/agents",
            get(agents::list_agents).post(agents::create_agent),
        )
        .route(
            "/api/v1/agents/{id}",
            get(agents::get_agent)
                .patch(agents::update_agent)
                .delete(agents::delete_agent),
        )
        .route(
            "/api/v1/agent-roles",
            get(agents::list_agent_roles).post(agents::create_agent_role),
        )
        .route(
            "/api/v1/agent-roles/{id}",
            get(agents::get_agent_role)
                .patch(agents::update_agent_role)
                .delete(agents::delete_agent_role),
        )
        // Sessions & Conversation History (`A9`, `A10`, `M3`, `M4`)
        .route(
            "/api/v1/sessions",
            get(sessions::list_sessions).post(sessions::create_session),
        )
        .route(
            "/api/v1/sessions/{id}",
            get(sessions::get_session)
                .patch(sessions::update_session)
                .delete(sessions::delete_session),
        )
        .route(
            "/api/v1/sessions/{id}/messages",
            get(sessions::list_messages).post(sessions::post_message),
        )
        .route("/api/v1/sessions/{id}/steer", post(sessions::steer_session))
        // Tasks & Events (`A1`, `A2`, `E1`, `E6`, `E8`, `E9`, `F9`, `K7`, `M4`)
        .route(
            "/api/v1/tasks",
            get(tasks::list_tasks).post(tasks::create_task),
        )
        .route("/api/v1/tasks/{id}", get(tasks::get_task))
        .route("/api/v1/tasks/{id}/cancel", post(tasks::cancel_task))
        .route("/api/v1/tasks/{id}/pause", post(tasks::pause_task))
        .route("/api/v1/tasks/{id}/resume", post(tasks::resume_task))
        .route("/api/v1/tasks/{id}/retry", post(tasks::retry_task))
        .route("/api/v1/tasks/{id}/events", get(tasks::list_task_events))
        .route("/api/v1/tasks/{id}/subagents", get(tasks::list_subagents))
        .route("/api/v1/tasks/{id}/delegate", post(tasks::delegate_task))
        .route(
            "/api/v1/tasks/{id}/subagents/aggregate",
            post(tasks::aggregate_task_subagents),
        )
        .route(
            "/api/v1/tasks/{id}/subagents/{run_id}/message",
            post(tasks::send_subagent_message),
        )
        .route(
            "/api/v1/tasks/{id}/messages",
            get(tasks::list_task_agent_messages),
        )
        // Memory System (`B1`–`B6`, Group G)
        .route(
            "/api/v1/memories",
            get(forward_memory_route).post(forward_memory_route),
        )
        .route(
            "/api/v1/memories/{id}",
            patch(forward_memory_route).delete(forward_memory_route),
        )
        // Skills System (`C1`–`C6`, `M1`, Group H)
        .route(
            "/api/v1/skills",
            get(skills::list_skills).post(skills::create_skill),
        )
        .route(
            "/api/v1/skills/learning-patterns",
            get(skills::list_learning_patterns),
        )
        .route(
            "/api/v1/skills/{id}",
            get(skills::get_skill)
                .patch(skills::update_skill)
                .delete(skills::delete_skill),
        )
        .route("/api/v1/skills/{id}/validate", post(skills::validate_skill))
        // Category M: Goals, Batches, Workflows, Data Exports & Backups (`M2`, `M5`, `M6`, `M8`, `M9`)
        .route(
            "/api/v1/goals",
            get(goals::list_goals).post(goals::create_goal),
        )
        .route(
            "/api/v1/goals/{id}",
            get(goals::get_goal)
                .patch(goals::update_goal)
                .delete(goals::delete_goal),
        )
        .route("/api/v1/goals/{id}/decompose", post(goals::decompose_goal))
        .route(
            "/api/v1/batches",
            get(batches::list_batches).post(batches::create_batch),
        )
        .route("/api/v1/batches/{id}", get(batches::get_batch))
        .route("/api/v1/batches/{id}/cancel", post(batches::cancel_batch))
        .route("/api/v1/batches/{id}/resume", post(batches::resume_batch))
        .route(
            "/api/v1/workflows",
            get(workflows::list_workflows).post(workflows::create_workflow),
        )
        .route(
            "/api/v1/workflows/{id}",
            get(workflows::get_workflow).patch(workflows::update_workflow),
        )
        .route(
            "/api/v1/workflows/{id}/execute",
            post(workflows::execute_workflow),
        )
        .route("/api/v1/workflow-runs", get(workflows::list_workflow_runs))
        .route(
            "/api/v1/workflow-runs/{id}",
            get(workflows::get_workflow_run),
        )
        .route(
            "/api/v1/workflow-runs/{id}/cancel",
            post(workflows::cancel_workflow_run),
        )
        .route(
            "/api/v1/data-exports",
            get(data_exports::download_data_export).post(data_exports::create_data_export),
        )
        .route(
            "/api/v1/backups",
            get(backups::list_backups).post(backups::create_backup),
        )
        .route(
            "/api/v1/backups/{id}/restore",
            post(backups::restore_backup),
        )
        // Providers & Models (`A6`, `A7`, `L2`)
        .route(
            "/api/v1/providers",
            get(providers::list_providers).post(providers::create_provider),
        )
        .route("/api/v1/providers/{id}", patch(providers::update_provider))
        .route(
            "/api/v1/providers/{id}/test",
            post(providers::test_provider),
        )
        .route(
            "/api/v1/models",
            get(providers::list_models).post(providers::register_model),
        )
        // Tools, MCP, Process Management & Execution Logs (`D1`, `D4`, `D7`, `D8`, `D10`, `D11`, `M7`)
        .route(
            "/api/v1/tools",
            get(tools::list_tools).post(tools::register_tool),
        )
        .route("/api/v1/tools/{id}", patch(tools::update_tool))
        // Plugins (`L1`)
        .route(
            "/api/v1/plugins",
            get(plugins::list_plugins).post(plugins::install_plugin),
        )
        .route(
            "/api/v1/plugins/{id}",
            get(plugins::get_plugin)
                .patch(plugins::update_plugin)
                .delete(plugins::delete_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/validate",
            post(plugins::validate_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/approve",
            post(plugins::approve_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/activate",
            post(plugins::activate_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/deactivate",
            post(plugins::deactivate_plugin),
        )
        .route(
            "/api/v1/mcp-servers",
            get(tools::list_mcp_servers).post(tools::create_mcp_server),
        )
        .route("/api/v1/mcp-servers/{id}", patch(tools::update_mcp_server))
        .route("/api/v1/processes", get(tools::list_processes))
        .route("/api/v1/processes/{id}/kill", post(tools::kill_process))
        .route("/api/v1/tool-executions", get(tools::list_tool_executions))
        // Observability, Tracing, Logs, Errors, Usage & Metrics (`K1`–`K5`, `K9`, Group O)
        .route("/api/v1/usage", get(observability::get_usage))
        .route("/api/v1/metrics", get(observability::get_metrics))
        .route("/api/v1/logs", get(observability::list_logs))
        .route("/api/v1/errors", get(observability::list_errors))
        .route("/api/v1/traces", get(observability::list_traces))
        .route(
            "/api/v1/tasks/{id}/trace",
            get(observability::get_task_trace),
        )
        // Approvals, Permission Profiles, Secrets & Audit (`I1`–`I4`, `I7`)
        .route("/api/v1/approvals", get(approvals::list_approvals))
        .route(
            "/api/v1/approvals/{id}/decide",
            post(approvals::decide_approval),
        )
        .route(
            "/api/v1/permission-profiles",
            get(approvals::list_permission_profiles).post(approvals::create_permission_profile),
        )
        .route(
            "/api/v1/permission-profiles/{id}",
            get(approvals::get_permission_profile)
                .patch(approvals::update_permission_profile)
                .delete(approvals::delete_permission_profile),
        )
        .route(
            "/api/v1/secrets",
            get(secrets::list_secrets).post(secrets::upsert_secret),
        )
        .route("/api/v1/secrets/{id}", delete(secrets::delete_secret))
        .route("/api/v1/audit-logs", get(approvals::list_audit_logs))
        // Automation, Scheduling, Event Hooks & Webhooks (`F1`–`F9`, Groups J, P, U)
        .route(
            "/api/v1/jobs",
            get(automation::list_jobs).post(automation::create_job),
        )
        .route(
            "/api/v1/jobs/{id}",
            patch(automation::update_job).delete(automation::delete_job),
        )
        .route("/api/v1/jobs/{id}/trigger", post(automation::trigger_job))
        .route(
            "/api/v1/hooks",
            get(automation::list_hooks).post(automation::create_hook),
        )
        .route(
            "/api/v1/hooks/{id}",
            patch(automation::update_hook).delete(automation::delete_hook),
        )
        .route(
            "/api/v1/webhooks",
            get(automation::list_webhooks).post(automation::create_webhook),
        )
        .route(
            "/api/v1/webhooks/{id}",
            patch(automation::update_webhook).delete(automation::delete_webhook),
        )
        .route("/webhooks/{route_token}", post(automation::webhook_ingress))
        // Workspace, Files, Patches, Git & Checkpoints (`G1`–`G4`, `G7`–`G8`, Group L)
        .route(
            "/api/v1/workspaces",
            get(workspaces::list_workspaces).post(workspaces::create_workspace),
        )
        .route(
            "/api/v1/workspaces/{id}",
            get(workspaces::get_workspace)
                .patch(workspaces::update_workspace)
                .delete(workspaces::delete_workspace),
        )
        .route(
            "/api/v1/workspaces/{id}/files",
            get(workspaces::list_workspace_files),
        )
        .route(
            "/api/v1/workspaces/{id}/files/content",
            get(workspaces::read_workspace_file_content)
                .put(workspaces::write_workspace_file_content),
        )
        .route(
            "/api/v1/workspaces/{id}/patches/preview",
            post(workspaces::preview_workspace_patch),
        )
        .route(
            "/api/v1/workspaces/{id}/patches/apply",
            post(workspaces::apply_workspace_patch),
        )
        .route(
            "/api/v1/workspaces/{id}/git/status",
            get(workspaces::git_workspace_status),
        )
        .route(
            "/api/v1/workspaces/{id}/git/diff",
            get(workspaces::git_workspace_diff),
        )
        .route(
            "/api/v1/workspaces/{id}/git/log",
            get(workspaces::git_workspace_log),
        )
        .route(
            "/api/v1/workspaces/{id}/checkpoints",
            get(workspaces::list_workspace_checkpoints),
        )
        .route(
            "/api/v1/checkpoints/{id}/preview",
            get(workspaces::preview_checkpoint_rollback),
        )
        .route(
            "/api/v1/checkpoints/{id}/rollback",
            post(workspaces::rollback_checkpoint),
        )
        // Artifacts (`G5`, Group M)
        .route(
            "/api/v1/artifacts",
            get(artifacts::list_artifacts).post(artifacts::create_artifact),
        )
        .route(
            "/api/v1/artifacts/{id}",
            get(artifacts::get_artifact).delete(artifacts::delete_artifact),
        )
        .route(
            "/api/v1/artifacts/{id}/download",
            get(artifacts::download_artifact),
        )
        // Multimodal Media Endpoints (`J1`–`J7`)
        .route(
            "/api/v1/media/vision/analyze",
            post(multimodal::analyze_vision),
        )
        .route(
            "/api/v1/media/images/generate",
            post(multimodal::generate_image),
        )
        .route(
            "/api/v1/media/audio/transcribe",
            post(multimodal::transcribe_audio),
        )
        .route(
            "/api/v1/media/audio/speech",
            post(multimodal::synthesize_speech),
        )
        .route(
            "/api/v1/media/documents/extract",
            post(multimodal::extract_document),
        )
        // WebSocket Gateway (`H4`, `A8`)
        .route("/api/v1/ws", get(ws::ws_upgrade))
        // OpenAI-Compatible API (`L3`, `A8`)
        .route("/v1/models", get(openai_compat::list_openai_models))
        .route(
            "/v1/chat/completions",
            post(openai_compat::chat_completions),
        )
        // Web UI SPA & Static Asset Fallback (`H1`, `H3`)
        .fallback(web_static::serve_web_spa)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            gateway_security_and_rate_limit,
        ))
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn gateway_security_and_rate_limit(
    State(state): State<Arc<AppState>>,
    mut req: axum::extract::Request,
    next: Next,
) -> Response<axum::body::Body> {
    let path = req.uri().path().to_string();
    let method_str = req.method().to_string();
    let req_id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("req_{}", crate::core::ids::new_id()));
    let corr_id = req
        .headers()
        .get("x-correlation-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("cor_{}", crate::core::ids::new_id()));
    if let Ok(hv) = HeaderValue::from_str(&req_id) {
        req.headers_mut()
            .insert(HeaderName::from_static("x-request-id"), hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&corr_id) {
        req.headers_mut()
            .insert(HeaderName::from_static("x-correlation-id"), hv);
    }

    let is_api_surface = path.starts_with("/api/") || path.starts_with("/v1/");

    if is_api_surface {
        let client_key = format!(
            "api:{}",
            client_key_from_headers(req.headers(), &state.config.server.trusted_proxies)
        );
        let (allowed, wait_secs) = state
            .rate_limiter
            .allow(
                &client_key,
                state.config.server.api_rate_limit_per_min,
                state.config.server.api_rate_limit_burst,
            )
            .await;
        if !allowed {
            let mut resp = api_err(
                &state,
                CraftoriaError::RateLimited("API gateway rate limit exceeded".into()),
                &req_id,
            );
            if let Ok(hv) = HeaderValue::from_str(&wait_secs.to_string()) {
                resp.headers_mut().insert("retry-after", hv);
            }
            if let Ok(hv) = HeaderValue::from_str(&corr_id) {
                resp.headers_mut().insert("x-correlation-id", hv);
            }
            return resp;
        }
    }

    let http_span = info_span!(
        "http.request",
        method = %method_str,
        path = %path,
        request_id = %req_id,
        correlation_id = %corr_id,
    );
    let mut resp = next.run(req).instrument(http_span).await;
    let headers = resp.headers_mut();
    if let Ok(hv) = HeaderValue::from_str(&req_id) {
        headers.insert(HeaderName::from_static("x-request-id"), hv);
    }
    if let Ok(hv) = HeaderValue::from_str(&corr_id) {
        headers.insert(HeaderName::from_static("x-correlation-id"), hv);
    }
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if !path.starts_with("/api/") && !path.starts_with("/v1/") {
        headers.insert(
            "content-security-policy",
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self' ws: wss:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
            ),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CraftoriaPorts;
    use crate::core::AppConfig;
    use crate::security::AuthPrincipal;
    use axum::body::Body;
    use axum::http::Method;
    use tempfile::TempDir;

    fn test_principal(scopes: Vec<&str>) -> AuthPrincipal {
        AuthPrincipal {
            user_id: "usr_owner".to_owned(),
            device_id: Some("dev_test".to_owned()),
            auth_session_id: Some("ases_test".to_owned()),
            scopes: scopes.into_iter().map(ToOwned::to_owned).collect(),
        }
    }

    fn test_ctx(req_id: &str) -> RequestContext {
        RequestContext {
            request_id: req_id.to_owned(),
            correlation_id: format!("cor_{req_id}"),
            idempotency_key: None,
        }
    }

    #[tokio::test]
    async fn memory_http_bridge_enforces_authenticated_principal_scopes() {
        let tmp = TempDir::new().expect("tempdir");
        let mut cfg = AppConfig::default();
        cfg.database.path = tmp.path().join("mem_scope.db");
        let state = AppState::initialize(cfg, CraftoriaPorts::default())
            .await
            .expect("init AppState");

        // 1. Full-access owner (`*`) can write and read.
        let post_req = axum::extract::Request::builder()
            .method(Method::POST)
            .uri("/api/v1/memories")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "scope_type": "user",
                    "scope_id": "default",
                    "content": "Owner scoped memory.",
                    "tags": ["scope_test"]
                })
                .to_string(),
            ))
            .expect("post req");
        let post_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["*"])),
            test_ctx("req_owner_post"),
            post_req,
        )
        .await;
        assert_eq!(post_resp.status(), StatusCode::CREATED);
        let post_bytes = axum::body::to_bytes(post_resp.into_body(), 1024 * 1024)
            .await
            .expect("read post body");
        let created_json: serde_json::Value =
            serde_json::from_slice(&post_bytes).expect("parse created json");
        let mem_id = created_json["data"]["id"]
            .as_str()
            .expect("created memory id")
            .to_owned();

        let owner_get_req = axum::extract::Request::builder()
            .method(Method::GET)
            .uri("/api/v1/memories?scope_type=user&scope_id=default")
            .body(Body::empty())
            .expect("owner get req");
        let owner_get_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["*"])),
            test_ctx("req_owner_get"),
            owner_get_req,
        )
        .await;
        assert_eq!(owner_get_resp.status(), StatusCode::OK);

        // 2. Read-only principal (`memories:read`) can read, but cannot write/patch/delete.
        let ro_get_req = axum::extract::Request::builder()
            .method(Method::GET)
            .uri("/api/v1/memories?scope_type=user&scope_id=default")
            .body(Body::empty())
            .expect("ro get req");
        let ro_get_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["memories:read"])),
            test_ctx("req_ro_get"),
            ro_get_req,
        )
        .await;
        assert_eq!(ro_get_resp.status(), StatusCode::OK);

        let ro_post_req = axum::extract::Request::builder()
            .method(Method::POST)
            .uri("/api/v1/memories")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "scope_type": "user",
                    "scope_id": "default",
                    "content": "Should be denied."
                })
                .to_string(),
            ))
            .expect("ro post req");
        let ro_post_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["memories:read"])),
            test_ctx("req_ro_post"),
            ro_post_req,
        )
        .await;
        assert_eq!(ro_post_resp.status(), StatusCode::FORBIDDEN);

        let ro_patch_req = axum::extract::Request::builder()
            .method(Method::PATCH)
            .uri(format!("/api/v1/memories/{mem_id}"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({ "content": "Unauthorized edit" }).to_string(),
            ))
            .expect("ro patch req");
        let ro_patch_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["memories:read"])),
            test_ctx("req_ro_patch"),
            ro_patch_req,
        )
        .await;
        assert_eq!(ro_patch_resp.status(), StatusCode::FORBIDDEN);

        let ro_delete_req = axum::extract::Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/v1/memories/{mem_id}"))
            .body(Body::empty())
            .expect("ro delete req");
        let ro_delete_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["memories:read"])),
            test_ctx("req_ro_delete"),
            ro_delete_req,
        )
        .await;
        assert_eq!(ro_delete_resp.status(), StatusCode::FORBIDDEN);

        // 3. Principal without memory permissions is denied on both read and write.
        let none_get_req = axum::extract::Request::builder()
            .method(Method::GET)
            .uri("/api/v1/memories?scope_type=user&scope_id=default")
            .body(Body::empty())
            .expect("none get req");
        let none_get_resp = forward_memory_route(
            State(state.clone()),
            AuthUser(test_principal(vec!["sessions:read"])),
            test_ctx("req_none_get"),
            none_get_req,
        )
        .await;
        assert_eq!(none_get_resp.status(), StatusCode::FORBIDDEN);

        let none_post_req = axum::extract::Request::builder()
            .method(Method::POST)
            .uri("/api/v1/memories")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "scope_type": "user",
                    "scope_id": "default",
                    "content": "Should also be denied."
                })
                .to_string(),
            ))
            .expect("none post req");
        let none_post_resp = forward_memory_route(
            State(state),
            AuthUser(test_principal(vec![])),
            test_ctx("req_none_post"),
            none_post_req,
        )
        .await;
        assert_eq!(none_post_resp.status(), StatusCode::FORBIDDEN);
    }
}
