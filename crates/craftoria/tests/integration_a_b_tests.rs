mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::wait_for_task_status;
use craftoria::agent::CreateAgentInput;
use craftoria::agent::runtime::{PlanningMode, StreamCoordinator, SubmitSessionMessageInput};
use craftoria::agent::session::CreateSessionInput;
use craftoria::contracts::{MemoryPort, SessionMemoryNote};
use craftoria::core::types::{ProviderType, TaskStatus};
use craftoria::events::StreamFrame;
use craftoria::memory::{
    CreateMemoryInput, MemoryPortAdapter, MemoryRuntimePort, MemoryScope, MemorySearchQuery,
    MemoryTrustLevel, RuntimeMemoryContextRequest, SearchMatchMode, SecretHandlingPolicy,
};
use craftoria::providers::{
    CreateModelInput, CreateProviderInput, MockProviderAdapter, StreamChunk,
};
use craftoria::security::CallerContext;
use craftoria::{AppState, CraftoriaPorts};
use tempfile::TempDir;
use tower::ServiceExt;

#[tokio::test]
async fn integrated_runtime_retrieves_scoped_memories_and_records_session_notes_via_http_and_adapter()
 {
    let temp_dir = TempDir::new().expect("tempdir");
    let db_path = temp_dir.path().join("integrated_ab.db");
    let config = common::test_config(db_path, true);

    // Default CraftoriaPorts wires MemoryPortAdapter -> MemoryService -> shared Database.
    let state = AppState::initialize(config, CraftoriaPorts::default())
        .await
        .expect("init integrated AppState");

    let user_id = state
        .auth
        .ensure_owner_user("owner", "test-password-123")
        .await
        .expect("ensure owner");
    let (token, _, _) = state
        .auth
        .issue_device_session(&user_id, "qa-suite", "api_client", 24)
        .await
        .expect("issue token");

    let ws_a_dir = temp_dir.path().join("ws_a");
    let ws_b_dir = temp_dir.path().join("ws_b");
    std::fs::create_dir_all(&ws_a_dir).expect("ws_a dir");
    std::fs::create_dir_all(&ws_b_dir).expect("ws_b dir");
    let ws_a = "ws_alpha".to_string();
    let ws_b = "ws_beta".to_string();
    {
        let mut tx = state.db.begin_write().await.expect("begin write");
        sqlx::query("INSERT INTO workspaces (id, name, root_path) VALUES (?, ?, ?), (?, ?, ?)")
            .bind(&ws_a)
            .bind("Alpha")
            .bind(ws_a_dir.to_string_lossy().as_ref())
            .bind(&ws_b)
            .bind("Beta")
            .bind(ws_b_dir.to_string_lossy().as_ref())
            .execute(&mut *tx)
            .await
            .expect("insert workspaces");
        tx.commit().await.expect("commit workspaces");
    }

    let app = state.router();

    // 1. Store User, Project A, and Project B memories via Group G HTTP endpoints.
    for (scope_type, scope_id, content) in [
        ("user", "default", "User prefers concise Rust responses."),
        (
            "project",
            "ws_alpha",
            "Alpha project uses cargo test --offline.",
        ),
        ("project", "ws_beta", "BETA_SECRET_MARKER_DO_NOT_LEAK"),
    ] {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/memories")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "scope_type": scope_type,
                    "scope_id": scope_id,
                    "content": content,
                    "tags": ["qa"]
                })
                .to_string(),
            ))
            .expect("build request");
        let resp = app
            .clone()
            .oneshot(req)
            .await
            .expect("POST /api/v1/memories");
        assert_eq!(resp.status(), StatusCode::CREATED);
    }

    // 2. Register mock provider/model & agent, then run a task in ws_alpha.
    let prov = state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "mock-ab".to_string(),
            provider_type: ProviderType::Custom,
            base_url: Some("https://mock.craftoria.local/v1".to_string()),
            api_key: Some("sk-mock-secret-key-1234567890".to_string()),
            config_json: serde_json::json!({}),
            enabled: true,
        })
        .await
        .expect("create provider");
    let model = state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: prov.id.clone(),
            model_name: "mock-ab-model".to_string(),
            display_name: Some("Mock AB".to_string()),
            context_window: 16_000,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 1000,
            output_cost_micro_usd_per_1k: 2000,
            enabled: true,
        })
        .await
        .expect("register model");
    let mock = MockProviderAdapter::new(ProviderType::Custom);
    state
        .adapter_registry
        .register_override(prov.id.clone(), Arc::new(mock.clone()));

    mock.push_text("Verified Alpha memory.");

    let agent = state
        .agents
        .create_agent(CreateAgentInput {
            name: "AB Agent".to_string(),
            role_id: "role_coder".to_string(),
            workspace_id: Some(ws_a.clone()),
            permission_profile_id: "prof_standard".to_string(),
            preferred_model_id: Some(model.id.clone()),
            config_json: serde_json::json!({}),
        })
        .await
        .expect("create agent");

    let session = state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent.id.clone(),
                workspace_id: Some(ws_a.clone()),
                title: Some("AB Session".to_string()),
            },
            "cor_ab_sess",
        )
        .await
        .expect("create session");

    let (_, task) = state
        .runtime
        .submit_session_message(SubmitSessionMessageInput {
            session_id: session.id.clone(),
            content: "Recall cargo test command and user preference".to_string(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: Some(model.id.clone()),
            planning_mode: PlanningMode::Auto,
            correlation_id: "cor_ab_1".to_string(),
        })
        .await
        .expect("submit task");

    let done = wait_for_task_status(
        &state,
        &task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Completed);

    let recorded = mock.recorded_requests();
    assert_eq!(recorded.len(), 1);
    let system_prompt = &recorded[0].messages[0].content;
    assert!(system_prompt.contains("Alpha project uses cargo test --offline."));
    assert!(system_prompt.contains("User prefers concise Rust responses."));
    assert!(!system_prompt.contains("BETA_SECRET_MARKER_DO_NOT_LEAK"));

    // 3. Verify MemoryPort::record_session_note persists to Category B and is readable via HTTP.
    let adapter = MemoryPortAdapter::new(Arc::new(state.memory.clone()));
    adapter
        .record_session_note(SessionMemoryNote {
            session_id: session.id.clone(),
            content: "Session note: Alpha tests verified.".to_string(),
            tags: vec!["compaction_summary".to_string()],
            expires_at: None,
        })
        .await
        .expect("record session note");

    let list_req = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/v1/memories?scope_type=session&scope_id={}",
            session.id
        ))
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .expect("build GET memories");
    let list_resp = app.oneshot(list_req).await.expect("GET /api/v1/memories");
    assert_eq!(list_resp.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(list_resp.into_body(), 1024 * 1024)
        .await
        .expect("read body");
    let body_text = String::from_utf8(body_bytes.to_vec()).expect("utf8");
    assert!(body_text.contains("Session note: Alpha tests verified."));
}

#[tokio::test]
async fn security_fixes_enforce_subagent_supersede_untrusted_origin_tag_and_ws_redaction() {
    let temp_dir = TempDir::new().expect("tempdir");
    let db_path = temp_dir.path().join("security_ab.db");
    let config = common::test_config(db_path, false);
    let state = AppState::initialize(config, CraftoriaPorts::default())
        .await
        .expect("init AppState");

    let parent_caller = CallerContext::main_agent("agent_parent", None, Some("sess_sec".into()));
    let subagent_caller =
        CallerContext::subagent("agent_child", "agent_parent", None, Some("sess_sec".into()));

    // 1. Subagent cannot supersede parent-authored session memory.
    let parent_mem = state
        .memory
        .store_memory(
            &parent_caller,
            CreateMemoryInput {
                scope: MemoryScope::session("sess_sec"),
                content: "Parent session finding.".to_string(),
                tags: vec!["sk-ant-1234567890abcdef".to_string()],
                source_session_id: None,
                expires_at: None,
                supersedes_memory_id: None,
                deduplicate: false,
                trust_level: MemoryTrustLevel::AgentExtracted,
                secret_policy: SecretHandlingPolicy::Redact,
            },
        )
        .await
        .expect("parent store");

    // 3. Verify secret in tag was redacted.
    assert!(parent_mem.redacted);
    assert_eq!(parent_mem.memory.tags, vec!["[REDACTED]"]);

    let supersede_err = state
        .memory
        .store_memory(
            &subagent_caller,
            CreateMemoryInput {
                scope: MemoryScope::session("sess_sec"),
                content: "Child overwrite attempt.".to_string(),
                tags: vec![],
                source_session_id: None,
                expires_at: None,
                supersedes_memory_id: Some(parent_mem.memory.id.clone()),
                deduplicate: false,
                trust_level: MemoryTrustLevel::AgentExtracted,
                secret_policy: SecretHandlingPolicy::Redact,
            },
        )
        .await
        .expect_err("subagent supersede of parent memory must fail");
    assert_eq!(supersede_err.error_code(), "SUBAGENT_CURATION_FORBIDDEN");

    // 2. untrusted_origin=true forces UntrustedExternal on Session writes & hides from default context.
    let untrusted_caller = CallerContext::main_agent("agent_parent", None, Some("sess_sec".into()))
        .with_untrusted_origin(true);
    let untrusted_write = state
        .memory
        .store_memory(
            &untrusted_caller,
            CreateMemoryInput {
                scope: MemoryScope::session("sess_sec"),
                content: "Untrusted external webpage snippet.".to_string(),
                tags: vec![],
                source_session_id: None,
                expires_at: None,
                supersedes_memory_id: None,
                deduplicate: false,
                trust_level: MemoryTrustLevel::UserCurated,
                secret_policy: SecretHandlingPolicy::Redact,
            },
        )
        .await
        .expect("untrusted session store");
    assert_eq!(
        untrusted_write.memory.trust_level,
        MemoryTrustLevel::UntrustedExternal
    );

    let ctx_bundle = state
        .memory
        .retrieve_for_context(
            &parent_caller,
            RuntimeMemoryContextRequest {
                user_id: None,
                agent_id: "agent_parent".to_string(),
                workspace_id: None,
                session_id: Some("sess_sec".to_string()),
                query: None,
                max_results_per_scope: 10,
                include_untrusted: false,
            },
        )
        .await
        .expect("retrieve context");
    assert!(ctx_bundle.session_memories.iter().all(|h| {
        !h.memory
            .content
            .contains("Untrusted external webpage snippet.")
    }));

    let search_all = state
        .memory
        .search_scoped(
            &parent_caller,
            MemorySearchQuery {
                scope: MemoryScope::session("sess_sec"),
                q: None,
                tags: vec![],
                match_mode: SearchMatchMode::AnyTermRanked,
                include_expired: false,
                include_superseded: false,
                include_untrusted: true,
                cursor: None,
                limit: 10,
            },
        )
        .await
        .expect("search including untrusted");
    assert!(
        search_all
            .items
            .iter()
            .any(|h| h.memory.id == untrusted_write.memory.id)
    );

    // 4. WebSocket StreamCoordinator redacts secrets in TextDelta frames in flight.
    let mut rx = state.events.subscribe_stream();
    let (tx, handle) = StreamCoordinator::spawn_forwarder(
        state.events.clone(),
        state.redactor.clone(),
        "task_ws_sec".to_string(),
        Some("sess_sec".to_string()),
        "msg_ws_sec".to_string(),
        "model_1".to_string(),
        "cor_ws_sec".to_string(),
    );
    tx.send(StreamChunk::TextDelta(
        "Here is secret sk-ant-1234567890abcdef".to_string(),
    ))
    .await
    .expect("send chunk");
    drop(tx);
    handle.await.expect("forwarder finished");

    let mut saw_redacted_delta = false;
    while let Ok(frame) = rx.try_recv() {
        if let StreamFrame::TextDelta { delta, .. } = frame {
            assert!(!delta.contains("sk-ant-1234567890abcdef"));
            assert!(delta.contains("[REDACTED]"));
            saw_redacted_delta = true;
        }
    }
    assert!(saw_redacted_delta);
}
