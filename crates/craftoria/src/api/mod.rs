pub mod agents;
pub mod approvals;
pub mod artifacts;
pub mod automation;
pub mod extractors;
pub mod health;
pub mod memory;
pub mod openai_compat;
pub mod providers;
pub mod sessions;
pub mod skills;
pub mod tasks;
pub mod tools;
pub mod workspaces;
pub mod ws;

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderValue, Request, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext};
use crate::security::CallerContext;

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

    let caller = CallerContext::owner(principal.user_id, principal.scopes)
        .with_request_id(ctx.request_id)
        .with_correlation_id(ctx.correlation_id);

    parts.extensions.insert(caller);
    let inner_req = Request::from_parts(parts, body_str);
    let inner_resp = MemoryRouter::new(state.memory.clone())
        .handle_request(inner_req)
        .await;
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
        CorsLayer::new().allow_origin(AllowOrigin::list(allowed_origins))
    };

    Router::new()
        // Health & System (`K8`)
        .route("/health", get(health::health_liveness))
        .route("/api/v1/system/status", get(health::system_status))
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
            "/api/v1/skills/{id}",
            get(skills::get_skill)
                .patch(skills::update_skill)
                .delete(skills::delete_skill),
        )
        .route("/api/v1/skills/{id}/validate", post(skills::validate_skill))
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
        .route(
            "/api/v1/mcp-servers",
            get(tools::list_mcp_servers).post(tools::create_mcp_server),
        )
        .route("/api/v1/mcp-servers/{id}", patch(tools::update_mcp_server))
        .route("/api/v1/processes", get(tools::list_processes))
        .route("/api/v1/processes/{id}/kill", post(tools::kill_process))
        .route("/api/v1/tool-executions", get(tools::list_tool_executions))
        // Approvals, Permission Profiles & Audit (`I1`–`I3`, `I7`)
        .route("/api/v1/approvals", get(approvals::list_approvals))
        .route(
            "/api/v1/approvals/{id}/decide",
            post(approvals::decide_approval),
        )
        .route(
            "/api/v1/permission-profiles",
            get(approvals::list_permission_profiles).post(approvals::create_permission_profile),
        )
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
        // WebSocket Gateway (`H4`, `A8`)
        .route("/api/v1/ws", get(ws::ws_upgrade))
        // OpenAI-Compatible API (`L3`, `A8`)
        .route("/v1/models", get(openai_compat::list_openai_models))
        .route(
            "/v1/chat/completions",
            post(openai_compat::chat_completions),
        )
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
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
