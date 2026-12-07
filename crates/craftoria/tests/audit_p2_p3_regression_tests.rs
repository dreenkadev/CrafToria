mod common;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use craftoria::agent::{CreateRoleInput, ExecutionPlan, PlanStep, PlanStepStatus};
use craftoria::core::AppConfig;
use craftoria::core::types::{MessageRole, ProviderType};
use craftoria::providers::{
    AdapterCallContext, NormalizedChatRequest, NormalizedChatResponse, ProviderAdapter,
    ProviderError, ProviderMessage, RequiredCapabilities, StreamChunk, ToolCallRequest,
};
use craftoria::storage::sweep_and_prune_outbox;
use craftoria::tools::registry::{DiscoverToolsTool, ToolContext, ToolHandler};

use common::TestHarness;

async fn http_json(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(tok) = token {
        builder = builder.header("authorization", format!("Bearer {tok}"));
    }
    let req_body = match body {
        Some(v) => Body::from(v.to_string()),
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).expect("request"))
        .await
        .expect("oneshot");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val)
}

#[tokio::test]
async fn f19_outbox_sweep_marks_processed_and_prunes_beyond_retention() {
    let h = TestHarness::new(true).await;

    // Insert 130 synthetic pending outbox rows.
    let mut tx = h.state.db.begin_write().await.expect("tx");
    for i in 0..130 {
        sqlx::query(
            "INSERT INTO system_events (event_id, event_type, source_domain, aggregate_id, schema_version, payload_json, correlation_id, delivery_status, created_at) VALUES (?, 'test.evt', 'infra', 'agg', 1, '{}', 'cor', 'pending', ?)",
        )
        .bind(format!("evt_test_{i:04}"))
        .bind(format!("2026-01-01T00:00:{:02}.{:03}Z", i / 10, (i % 10) * 100))
        .execute(&mut *tx)
        .await
        .expect("insert evt");
    }
    tx.commit().await.expect("commit");

    let (marked, pruned) = sweep_and_prune_outbox(&h.state.db, 100)
        .await
        .expect("sweep");
    assert!(
        marked >= 130,
        "expected >=130 marked processed, got {marked}"
    );
    assert!(pruned >= 30, "expected >=30 pruned, got {pruned}");

    let remaining_processed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM system_events WHERE delivery_status = 'processed'",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(remaining_processed, 100);
}

#[tokio::test]
async fn f24_discover_tools_and_api_enforce_role_allowed_tools() {
    let h = TestHarness::new(true).await;
    let role = h
        .state
        .agents
        .create_role(CreateRoleInput {
            name: "Read Only File Specialist".into(),
            description: Some("Only allowed read_file".into()),
            system_prompt: "You may only read files.".into(),
            allowed_tools: Some(vec!["read_file".into()]),
            default_model_id: None,
            default_profile_id: Some("prof_standard".into()),
        })
        .await
        .expect("create role");

    let ag = h
        .state
        .agents
        .create_agent(craftoria::agent::CreateAgentInput {
            name: "Restricted Role Agent".into(),
            role_id: role.id.clone(),
            workspace_id: None,
            permission_profile_id: "prof_standard".into(),
            preferred_model_id: None,
            config_json: json!({}),
        })
        .await
        .expect("create agent");

    // 1. Tool-level DiscoverToolsTool respects role.allowed_tools.
    let tool = DiscoverToolsTool {
        registry: h.state.tools_registry.clone(),
    };
    let ctx = ToolContext {
        task_id: "tsk_f24".into(),
        agent_id: ag.id.clone(),
        session_id: None,
        workspace_id: None,
        workspace_root: None,
        correlation_id: "cor_f24".into(),
    };
    let out = tool.execute(&ctx, json!({})).await.expect("discover");
    let parsed: Value = serde_json::from_str(&out.content).expect("json");
    let names: Vec<&str> = parsed["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, vec!["read_file"], "only read_file should be visible");

    // 2. HTTP GET /api/v1/tools?agent_id=... also enforces role.allowed_tools.
    let app = craftoria::api::build_router(h.state.clone());
    let (st, resp) = http_json(
        &app,
        "GET",
        &format!("/api/v1/tools?agent_id={}", ag.id),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let api_names: Vec<&str> = resp["data"]
        .as_array()
        .expect("api tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(api_names, vec!["read_file"]);
}

#[test]
fn f25_execution_plan_rejects_completing_step_with_incomplete_dependency() {
    let err = ExecutionPlan::new(vec![
        PlanStep {
            step_id: "step_1".into(),
            description: "Prerequisite".into(),
            status: PlanStepStatus::Pending,
            depends_on: vec![],
            notes: None,
        },
        PlanStep {
            step_id: "step_2".into(),
            description: "Dependent step".into(),
            status: PlanStepStatus::Completed,
            depends_on: vec!["step_1".into()],
            notes: None,
        },
    ])
    .expect_err("step_2 cannot be completed while step_1 is pending");
    assert!(
        err.to_string().contains("PLAN_DEPENDENCY_UNSATISFIED"),
        "unexpected error: {err}"
    );
}

struct PartialThenFailAdapter;

#[async_trait::async_trait]
impl ProviderAdapter for PartialThenFailAdapter {
    fn provider_type(&self) -> ProviderType {
        ProviderType::Custom
    }

    fn declared_capabilities(&self) -> craftoria::providers::AdapterCapabilities {
        craftoria::providers::AdapterCapabilities {
            streaming: true,
            tool_calling: true,
            vision: false,
            audio: false,
            image_gen: false,
            stt: false,
            tts: false,
        }
    }

    async fn chat_completion(
        &self,
        _ctx: &AdapterCallContext,
        _req: NormalizedChatRequest,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        Err(ProviderError::ServerError {
            status: 503,
            message: "unavailable".into(),
        })
    }

    async fn stream_completion(
        &self,
        _ctx: &AdapterCallContext,
        _req: NormalizedChatRequest,
        tx: tokio::sync::mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        let _ = tx
            .send(StreamChunk::TextDelta("partial-from-primary ".into()))
            .await;
        Err(ProviderError::ServerError {
            status: 503,
            message: "stream dropped mid-response".into(),
        })
    }

    async fn health_check(&self, _ctx: &AdapterCallContext) -> Result<u64, ProviderError> {
        Ok(1)
    }
}

#[tokio::test]
async fn f20_mid_stream_failure_never_falls_back_onto_same_stream() {
    let mut h = TestHarness::new(true).await;
    let (prov1_id, model1_id, _m1) = h
        .register_mock_model("primary_stream", "primary-m", 32_000, true, false, true)
        .await;
    let (_prov2_id, model2_id, mock2) = h
        .register_mock_model("fallback_stream", "fallback-m", 32_000, true, false, true)
        .await;

    h.state
        .adapter_registry
        .register_override(prov1_id, Arc::new(PartialThenFailAdapter));
    mock2.push_text("SHOULD NOT BE SPLICED INTO PRIMARY STREAM");

    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let err = h
        .state
        .fallback_executor
        .execute_with_fallback(
            None,
            None,
            None,
            None,
            "cor_f20_stream",
            Some(&model1_id),
            Some(&model2_id),
            None,
            &RequiredCapabilities {
                streaming: true,
                ..Default::default()
            },
            NormalizedChatRequest {
                model_name: "primary-m".into(),
                messages: vec![ProviderMessage {
                    role: MessageRole::User,
                    content: "hello".into(),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                }],
                tools: Vec::new(),
                temperature: None,
                max_tokens: Some(128),
                stream: true,
            },
            Some(tx),
        )
        .await
        .expect_err("mid-stream failure must NOT splice fallback model output");

    assert!(
        err.to_string().contains("STREAM_INTERRUPTED_MID_RESPONSE"),
        "expected STREAM_INTERRUPTED_MID_RESPONSE, got: {err}"
    );
    assert!(
        mock2.recorded_requests().is_empty(),
        "fallback model must never be called after partial deltas were already emitted"
    );
    let mut emitted = String::new();
    while let Ok(chunk) = rx.try_recv() {
        if let StreamChunk::TextDelta(t) = chunk {
            emitted.push_str(&t);
        }
    }
    assert_eq!(emitted, "partial-from-primary ");
}

#[tokio::test]
async fn f33_composite_session_cursor_does_not_skip_same_timestamp_rows() {
    let h = TestHarness::new(true).await;
    let ag = h
        .create_agent("Cursor Agent", "prof_standard", None, None)
        .await;

    // Seed 5 sessions with the EXACT same `created_at` timestamp.
    let same_ts = "2026-06-01T12:00:00.000Z";
    let mut tx = h.state.db.begin_write().await.expect("tx");
    for i in 1..=5 {
        sqlx::query(
            "INSERT INTO sessions (id, title, agent_id, status, created_at, updated_at) VALUES (?, ?, ?, 'active', ?, ?)",
        )
        .bind(format!("ses_same_ts_{i:02}"))
        .bind(format!("Same TS {i}"))
        .bind(&ag)
        .bind(same_ts)
        .bind(same_ts)
        .execute(&mut *tx)
        .await
        .expect("insert session");
    }
    tx.commit().await.expect("commit");

    let mut collected = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let (page, next) = h
            .state
            .sessions
            .list(None, None, cursor.as_deref(), 2)
            .await
            .expect("list page");
        for s in page {
            collected.push(s.id);
        }
        if next.is_none() {
            break;
        }
        cursor = next;
    }

    assert_eq!(
        collected.len(),
        5,
        "all 5 same-timestamp sessions must be returned without skips/dupes: {collected:?}"
    );
}

#[test]
fn f36_default_config_toml_loads_and_validates_cleanly() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/craftoria.default.toml");
    let raw = std::fs::read_to_string(&path).expect("read craftoria.default.toml");
    let cfg: AppConfig = toml::from_str(&raw).expect("parse craftoria.default.toml");
    cfg.validate().expect("default config must validate");
    let _ = ToolCallRequest {
        id: "tc_1".into(),
        name: "noop".into(),
        arguments: json!({}),
    };
}
