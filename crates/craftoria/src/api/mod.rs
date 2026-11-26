pub mod agents;
pub mod approvals;
pub mod extractors;
pub mod health;
pub mod openai_compat;
pub mod providers;
pub mod sessions;
pub mod tasks;
pub mod tools;
pub mod ws;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;

use crate::AppState;

pub fn build_router(state: Arc<AppState>) -> Router {
    let body_limit = state.config.server.max_request_body_bytes;
    let allowed_origins: Vec<axum::http::HeaderValue> = state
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
        // Agents (`E5`)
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
        // Tasks & Events (`A1`, `A2`, `F9`, `K7`, `M4`)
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
        // Providers & Models (`A6`, `A7`, `L2`)
        .route(
            "/api/v1/providers",
            get(providers::list_providers).post(providers::create_provider),
        )
        .route(
            "/api/v1/providers/{id}",
            axum::routing::patch(providers::update_provider),
        )
        .route(
            "/api/v1/providers/{id}/test",
            post(providers::test_provider),
        )
        .route(
            "/api/v1/models",
            get(providers::list_models).post(providers::register_model),
        )
        // Tools & Execution Logs (`D1`, `D10`, `D11`, `M7`)
        .route(
            "/api/v1/tools",
            get(tools::list_tools).post(tools::register_tool),
        )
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
