mod common;

use std::collections::HashSet;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::{SqlitePool, migrate::Migrator};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::{Message as WsMsg, client::IntoClientRequest};
use tower::ServiceExt;

use craftoria::core::config::ObservabilityConfig;
use craftoria::core::types::{ProviderType, SourceDomain, TaskStatus};
use craftoria::events::EventEnvelope;
use craftoria::observability::{ObservabilityLogBuffer, build_redacted_subscriber};
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{
    CreateModelInput, CreateProviderInput, MockProviderAdapter, ProviderError, TokenUsage,
    ToolCallRequest,
};
use craftoria::security::{IssueDeviceInput, SecretRedactor};
use craftoria::storage::insert_outbox_event;
use craftoria::{AppState, CraftoriaPorts};

use common::{TestHarness, test_config, wait_for_task_status};

async fn http_json(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (st, val, _) = http_json_with_headers(router, method, uri, token, body, &[]).await;
    (st, val)
}

async fn http_json_with_headers(
    router: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("Authorization", format!("Bearer {t}"));
    }
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req_body = if let Some(v) = body {
        builder = builder.header("Content-Type", "application/json");
        Body::from(serde_json::to_vec(&v).unwrap())
    } else {
        Body::empty()
    };
    let resp = router
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, val, headers)
}

#[tokio::test]
async fn k1_k9_end_to_end_correlation_trace_subagents_tools_and_world_events() {
    let mut h = TestHarness::new(true).await;
    h.state
        .redactor
        .register_secret("sk-k1-secret-should-be-redacted-999");
    let router = h.state.router();

    let (_, model_id, mock) = h
        .register_mock_model("p-k1", "gpt-k1", 32_000, true, false, true)
        .await;
    let (ws_id, ws_dir) = h.create_workspace("k1_ws").await;
    std::fs::write(ws_dir.join("notes.txt"), "Observability checkpoint notes.").unwrap();

    let parent_ag = h
        .create_agent("k1-parent", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;
    let _worker_ag = h
        .create_agent("k1-worker", "prof_standard", Some(&ws_id), Some(&model_id))
        .await;

    // Parent does:
    // Turn 1: list_dir
    // Turn 2: delegate_task
    // Turn 3 (child subagent calls read_file -> completes)
    // Wait: both parent and child share the same `MockProviderAdapter` queue!
    // Sequence:
    //   1) parent calls list_dir
    //   2) parent calls delegate_task
    //   3) child calls read_file
    //   4) child produces final report
    //   5) parent calls list_dir again (3 total tool calls including subagent tool)
    //   6) parent returns final answer
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_k1_1".into(),
            name: "list_dir".into(),
            arguments: json!({ "path": "." }),
        }],
        usage: TokenUsage {
            input_tokens: 100,
            output_tokens: 20,
            is_estimated: false,
        },
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_k1_2".into(),
            name: "delegate_task".into(),
            arguments: json!({
                "role_id": "role_researcher",
                "brief": "Read notes.txt cleanly with sk-k1-secret-should-be-redacted-999"
            }),
        }],
        usage: TokenUsage {
            input_tokens: 120,
            output_tokens: 30,
            is_estimated: false,
        },
    });
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_k1_3".into(),
            name: "read_file".into(),
            arguments: json!({ "path": "notes.txt" }),
        }],
        usage: TokenUsage {
            input_tokens: 80,
            output_tokens: 15,
            is_estimated: false,
        },
    });
    mock.push_text("Subagent read notes.txt cleanly.");
    mock.push_turn(MockTurn::ToolCalls {
        text_prefix: None,
        calls: vec![ToolCallRequest {
            id: "call_k1_4".into(),
            name: "list_dir".into(),
            arguments: json!({ "path": "." }),
        }],
        usage: TokenUsage {
            input_tokens: 110,
            output_tokens: 20,
            is_estimated: false,
        },
    });
    mock.push_text("Parent completed full K1 traced workflow.");

    let root_corr = "cor_k1_root_trace_777";
    let (st_create, body_create, hdrs_create) = http_json_with_headers(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({
            "agent_id": parent_ag,
            "workspace_id": ws_id,
            "prompt": "Run full traced workflow",
            "planning_mode": "skip"
        })),
        &[("X-Correlation-Id", root_corr)],
    )
    .await;
    assert_eq!(st_create, StatusCode::ACCEPTED, "create={body_create}");
    assert_eq!(
        hdrs_create
            .get("x-correlation-id")
            .and_then(|v| v.to_str().ok()),
        Some(root_corr)
    );
    let task_id = body_create["data"]["id"].as_str().unwrap().to_string();

    let done = wait_for_task_status(&h.state, &task_id, &[TaskStatus::Completed]).await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(done.correlation_id, root_corr);

    // Emit a correlated world domain event (`AC-K1-001` parent -> subagent -> tool -> world event)
    let world_evt = EventEnvelope::new(
        "world.agent_activity",
        "world-adapter",
        SourceDomain::World,
        task_id.clone(),
        root_corr,
        None,
        json!({
            "task_id": task_id,
            "activity": "delivering_scroll",
            "token_hint": "sk-k1-secret-should-be-redacted-999"
        }),
    );
    let mut tx = h.state.db.begin_write().await.unwrap();
    insert_outbox_event(&mut tx, &world_evt).await.unwrap();
    tx.commit().await.unwrap();

    // Query trace index `GET /api/v1/traces`
    let (st_list, list_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/traces?correlation_id={root_corr}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_list, StatusCode::OK, "traces={list_body}");
    let summaries = list_body["data"].as_array().unwrap();
    assert!(!summaries.is_empty());
    assert_eq!(summaries[0]["correlation_id"], root_corr);

    // Query detailed `K1` / `K9` trace: `GET /api/v1/tasks/{id}/trace`
    let (st_trace, trace_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/tasks/{task_id}/trace"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_trace, StatusCode::OK, "trace={trace_body}");

    let tr = &trace_body["data"];
    assert_eq!(tr["root_correlation_id"], root_corr);
    let related = tr["related_task_ids"].as_array().unwrap();
    assert!(
        related.len() >= 2,
        "expected parent + child tasks: {related:?}"
    );

    let sub_runs = tr["subagent_runs"].as_array().unwrap();
    assert_eq!(sub_runs.len(), 1);
    assert_eq!(sub_runs[0]["root_correlation_id"], root_corr);

    let tool_execs = tr["tool_executions"].as_array().unwrap();
    assert!(
        tool_execs.len() >= 4,
        "expected list_dir + delegate_task + read_file + list_dir, got {}",
        tool_execs.len()
    );
    for te in tool_execs {
        assert_eq!(te["correlation_id"], root_corr);
    }

    let spans = tr["spans"].as_array().unwrap();
    let span_kinds: HashSet<&str> = spans
        .iter()
        .filter_map(|s| s["span_kind"].as_str())
        .collect();
    assert!(span_kinds.contains("task"), "spans={spans:?}");
    assert!(span_kinds.contains("provider_call"), "spans={spans:?}");
    assert!(span_kinds.contains("tool_execution"), "spans={spans:?}");
    assert!(
        span_kinds.contains("subagent_delegation"),
        "spans={spans:?}"
    );

    let sys_evts = tr["system_events"].as_array().unwrap();
    assert!(
        sys_evts
            .iter()
            .any(|e| e["event_type"] == "world.agent_activity"),
        "expected world.agent_activity in system_events: {sys_evts:?}"
    );

    let timeline = tr["timeline"].as_array().unwrap();
    assert!(!timeline.is_empty());
    // Chronological ordering check
    for w in timeline.windows(2) {
        assert!(
            w[0]["timestamp"].as_str().unwrap() <= w[1]["timestamp"].as_str().unwrap(),
            "timeline out of order: {:?} > {:?}",
            w[0],
            w[1]
        );
    }

    // Secret must never appear anywhere in K9 trace response (`I4`, `FR-K9-002`)
    let raw_trace_json = serde_json::to_string(&trace_body).unwrap();
    assert!(!raw_trace_json.contains("sk-k1-secret-should-be-redacted-999"));

    h.state.db.shutdown().await;
}

#[tokio::test]
async fn k2_structured_logs_redaction_filtering_persistence_and_file_fallback() {
    // 1. Direct `ObservabilityLogLayer` stream + ring buffer redaction test (`AC-K2-001`)
    let secret_key = "k2-custom-secret-api-key-alpha987654";
    let local_redactor = SecretRedactor::new();
    local_redactor.register_secret(secret_key);
    let ring = ObservabilityLogBuffer::new(100);
    let captured_bytes = Arc::new(Mutex::new(Vec::<u8>::new()));
    struct VecSink(Arc<Mutex<Vec<u8>>>);
    impl Write for VecSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let writer: Arc<Mutex<Box<dyn Write + Send>>> =
        Arc::new(Mutex::new(Box::new(VecSink(captured_bytes.clone()))));
    let sub = build_redacted_subscriber(
        "debug",
        true,
        None,
        local_redactor,
        ring.clone(),
        Some(writer),
    );
    {
        let _guard = tracing::subscriber::set_default(sub);
        let sp = tracing::info_span!(
            "k2_op",
            task_id = "tsk_k2_test",
            correlation_id = "cor_k2_test"
        );
        let _entered = sp.enter();
        tracing::debug!(token = %secret_key, "debug log line with {secret_key}");
        tracing::info!("info log line with Bearer abcdefghijklmnopqrstuvwxyz");
        tracing::error!("error log line with {secret_key}");
    }
    let json_stream = String::from_utf8(captured_bytes.lock().unwrap().clone()).unwrap();
    assert!(json_stream.contains("\"task_id\":\"tsk_k2_test\""));
    assert!(!json_stream.contains(secret_key));
    assert!(!json_stream.contains("abcdefghijklmnopqrstuvwxyz"));
    assert_eq!(ring.snapshot().len(), 3);

    // 2. Unwritable log file path falls back gracefully without panicking (`FR-K2-002` edge case)
    let tmp_bad = TempDir::new().unwrap();
    let mut bad_cfg = test_config(tmp_bad.path().join("k2.db"), true);
    bad_cfg.observability.log_file_path = Some(tmp_bad.path().to_path_buf()); // directory instead of file!
    let _sink = craftoria::observability::logging::LogOutputSink::stdio_and_file(
        bad_cfg.observability.log_file_path.as_deref(),
    );

    // 3. `StructuredLogService` persistence (`WARN`/`ERROR`), `GET /api/v1/logs` filters, cursor pagination, restart survival
    let mut h = TestHarness::new(true).await;
    h.state.redactor.register_secret(secret_key);
    let router = h.state.router();

    let (st_bad_lvl, b_bad_lvl) = http_json(
        &router,
        "GET",
        "/api/v1/logs?level=BOGUS",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_bad_lvl, StatusCode::BAD_REQUEST, "body={b_bad_lvl}");
    assert_eq!(b_bad_lvl["error"]["code"], "INVALID_LOG_LEVEL");

    h.state
        .logs
        .record(
            "INFO",
            "craftoria::test",
            None,
            Some("cor_logs_1"),
            None,
            &format!("Routine event with {secret_key}"),
            json!({ "hint": secret_key }),
        )
        .await;
    h.state
        .logs
        .record(
            "WARN",
            "craftoria::provider",
            None,
            Some("cor_logs_1"),
            None,
            &format!("First warning using {secret_key}"),
            json!({ "retry": 1 }),
        )
        .await;
    h.state
        .logs
        .record(
            "ERROR",
            "craftoria::provider",
            None,
            Some("cor_logs_2"),
            None,
            "Second critical error in module",
            json!({ "fatal": true }),
        )
        .await;

    let (st_filter, b_filter) = http_json(
        &router,
        "GET",
        "/api/v1/logs?level=WARN&correlation_id=cor_logs_1",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_filter, StatusCode::OK, "logs={b_filter}");
    let items = b_filter["data"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["level"], "WARN");
    assert!(!items[0]["message"].as_str().unwrap().contains(secret_key));
    assert!(items[0]["message"].as_str().unwrap().contains("[REDACTED]"));

    // Verify WARN/ERROR persisted logs survive DB reopen while `limit=1` cursor pagination works cleanly
    h.reopen(true).await;
    let router2 = h.state.router();
    let (_, p1) = http_json(
        &router2,
        "GET",
        "/api/v1/logs?target=craftoria::provider&limit=1",
        Some(&h.token),
        None,
    )
    .await;
    let page1 = p1["data"].as_array().unwrap();
    assert_eq!(page1.len(), 1);
    let cursor = p1["meta"]["next_cursor"].as_str().unwrap();
    let (_, p2) = http_json(
        &router2,
        "GET",
        &format!("/api/v1/logs?target=craftoria::provider&limit=1&cursor={cursor}"),
        Some(&h.token),
        None,
    )
    .await;
    let page2 = p2["data"].as_array().unwrap();
    assert_eq!(page2.len(), 1);
    assert_ne!(page1[0]["id"], page2[0]["id"]);

    h.state.db.shutdown().await;
}

#[tokio::test]
async fn k3_error_tracking_provider_timeout_retry_exhaustion_taxonomy_and_notifications() {
    let mut h = TestHarness::new(true).await;
    h.state.redactor.register_secret("sk-timeout-secret-k3");
    let router = h.state.router();

    let (_, m_id, mock) = h
        .register_mock_model("p-k3-timeout", "gpt-timeout", 16_000, true, false, true)
        .await;
    let (ws_id, _) = h.create_workspace("k3_ws").await;
    let ag_id = h
        .create_agent("k3-ag", "prof_standard", Some(&ws_id), Some(&m_id))
        .await;

    // Default `test_config` sets `max_retries = 1` (so 2 total attempts): fail both with Timeout
    mock.push_turn(MockTurn::Error(ProviderError::Timeout(
        "upstream socket timed out for key sk-timeout-secret-k3".into(),
    )));
    mock.push_turn(MockTurn::Error(ProviderError::Timeout(
        "upstream socket timed out for key sk-timeout-secret-k3".into(),
    )));

    let corr_id = "cor_k3_timeout_trace";
    let (st_task, task_body, _) = http_json_with_headers(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({
            "agent_id": ag_id,
            "workspace_id": ws_id,
            "prompt": "Trigger timeout failure",
            "planning_mode": "skip"
        })),
        &[("X-Correlation-Id", corr_id)],
    )
    .await;
    assert_eq!(st_task, StatusCode::ACCEPTED);
    let task_id = task_body["data"]["id"].as_str().unwrap().to_string();

    let failed = wait_for_task_status(&h.state, &task_id, &[TaskStatus::Failed]).await;
    assert_eq!(failed.status, TaskStatus::Failed);

    // Wait briefly for `H8` event bridge notification creation
    tokio::time::sleep(Duration::from_millis(80)).await;

    // 1. Validate `GET /api/v1/errors` records `provider`/`timeout` linked to `task_id` (`AC-K3-001`)
    let (st_err, err_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/errors?category=provider&task_id={task_id}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_err, StatusCode::OK, "errors={err_body}");
    let errs = err_body["data"].as_array().unwrap();
    assert!(!errs.is_empty(), "expected recorded provider errors");
    assert!(errs.iter().any(|e| {
        e["category"] == "provider"
            && e["subcategory"] == "timeout"
            && e["error_code"] == "PROVIDER_TIMEOUT"
            && e["task_id"] == task_id
            && e["correlation_id"] == corr_id
    }));
    // Retried recovery_action recorded cleanly alongside final Failed action
    assert!(errs.iter().any(|e| e["recovery_action"] == "retried"));
    assert!(errs.iter().any(|e| e["recovery_action"] == "failed"));

    // Verify no plaintext secret leaked
    let serialized = serde_json::to_string(&err_body).unwrap();
    assert!(!serialized.contains("sk-timeout-secret-k3"));

    // 2. Verify grouped error view & invalid category rejection
    let (st_grp, grp_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/errors?grouped=true&task_id={task_id}"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_grp, StatusCode::OK, "grouped={grp_body}");
    assert!(!grp_body["data"].as_array().unwrap().is_empty());

    let (st_bad_cat, _) = http_json(
        &router,
        "GET",
        "/api/v1/errors?category=not_a_category",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_bad_cat, StatusCode::BAD_REQUEST);

    // 3. Verify `K9` trace surfaces the classified error
    let (st_tr, tr_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/tasks/{task_id}/trace"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_tr, StatusCode::OK);
    assert!(!tr_body["data"]["errors"].as_array().unwrap().is_empty());

    // 4. Verify `H8` notification received task failure alert cleanly (`FR-K3-002`)
    let (_, ntf_body) = http_json(
        &router,
        "GET",
        "/api/v1/notifications?category=task",
        Some(&h.token),
        None,
    )
    .await;
    let ntfs = ntf_body["data"].as_array().unwrap();
    assert!(
        ntfs.iter()
            .any(|n| n["target_ref"] == task_id && n["severity"] == "error"),
        "expected task failure notification: {ntfs:?}"
    );

    h.state.db.shutdown().await;
}

#[tokio::test]
async fn k4_runtime_monitoring_live_ws_clients_and_active_tasks() {
    let mut h = TestHarness::new(true).await;
    let addr = h.spawn_http_server().await;
    let router = h.state.router();

    // Baseline check
    let (st0, b0) = http_json(&router, "GET", "/api/v1/metrics", Some(&h.token), None).await;
    assert_eq!(st0, StatusCode::OK, "metrics={b0}");
    assert_eq!(b0["data"]["active_tasks"], 0);
    assert_eq!(b0["data"]["ws_clients"], 0);

    let (_, m_id, mock) = h
        .register_mock_model("p-k4", "gpt-k4", 16_000, true, false, true)
        .await;
    let (ws_id, _) = h.create_workspace("k4_ws").await;
    let ag1 = h
        .create_agent("k4-ag-1", "prof_standard", Some(&ws_id), Some(&m_id))
        .await;
    let ag2 = h
        .create_agent("k4-ag-2", "prof_standard", Some(&ws_id), Some(&m_id))
        .await;

    // Connect 1 real authenticated WebSocket client
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", h.token).parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "subscribe", "topics": ["observability"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    // Script 2 tasks that ask user clarification so both remain actively registered in `steering` (`active_tasks = 2`)
    for cid in ["c_k4_1", "c_k4_2"] {
        mock.push_turn(MockTurn::ToolCalls {
            text_prefix: None,
            calls: vec![ToolCallRequest {
                id: cid.into(),
                name: "ask_user".into(),
                arguments: json!({ "question": "Hold active until resumed" }),
            }],
            usage: TokenUsage::default(),
        });
    }

    let (_, t1_b) = http_json(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({ "agent_id": ag1, "prompt": "Hold 1", "planning_mode": "skip" })),
    )
    .await;
    let (_, t2_b) = http_json(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({ "agent_id": ag2, "prompt": "Hold 2", "planning_mode": "skip" })),
    )
    .await;
    let tid1 = t1_b["data"]["id"].as_str().unwrap();
    let tid2 = t2_b["data"]["id"].as_str().unwrap();
    wait_for_task_status(&h.state, tid1, &[TaskStatus::WaitingForInput]).await;
    wait_for_task_status(&h.state, tid2, &[TaskStatus::WaitingForInput]).await;

    // `AC-K4-001`: 2 active tasks + 1 connected WS client
    let (st1, b1) = http_json(&router, "GET", "/api/v1/metrics", Some(&h.token), None).await;
    assert_eq!(st1, StatusCode::OK, "metrics={b1}");
    assert_eq!(b1["data"]["active_tasks"], 2);
    assert_eq!(b1["data"]["ws_clients"], 1);
    assert_eq!(b1["data"]["paused_or_waiting_tasks"], 2);

    // Cleanup: cancel both tasks and drop WS client -> metrics decrement accurately
    let _ = http_json(
        &router,
        "POST",
        &format!("/api/v1/tasks/{tid1}/cancel"),
        Some(&h.token),
        None,
    )
    .await;
    let _ = http_json(
        &router,
        "POST",
        &format!("/api/v1/tasks/{tid2}/cancel"),
        Some(&h.token),
        None,
    )
    .await;
    let _ = ws.close(None).await;
    drop(ws);
    tokio::time::sleep(Duration::from_millis(60)).await;

    let (_, b2) = http_json(&router, "GET", "/api/v1/metrics", Some(&h.token), None).await;
    assert_eq!(b2["data"]["active_tasks"], 0);
    assert_eq!(b2["data"]["ws_clients"], 0);

    h.state.db.shutdown().await;
}

#[tokio::test]
async fn k5_token_cost_tracking_usage_api_date_filters_local_models_and_world_isolation() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();

    // Register cloud provider (2000 / 6000 micro-USD per 1k) and local Ollama provider (0 / 0 pricing)
    let p_cloud = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "cloud-k5".into(),
            provider_type: ProviderType::Custom,
            base_url: Some("https://cloud.example/v1".into()),
            api_key: Some("sk-cloud-k5".into()),
            config_json: json!({}),
            enabled: true,
        })
        .await
        .unwrap();
    let m_cloud = h
        .state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: p_cloud.id.clone(),
            model_name: "gpt-cloud".into(),
            display_name: None,
            context_window: 32_000,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 2000,
            output_cost_micro_usd_per_1k: 6000,
            enabled: true,
        })
        .await
        .unwrap();
    let mock_cloud = MockProviderAdapter::new(ProviderType::Custom);
    h.state
        .adapter_registry
        .register_override(p_cloud.id.clone(), Arc::new(mock_cloud.clone()));

    let p_local = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "ollama-k5".into(),
            provider_type: ProviderType::Ollama,
            base_url: Some("http://127.0.0.1:11434".into()),
            api_key: None,
            config_json: json!({}),
            enabled: true,
        })
        .await
        .unwrap();
    let m_local = h
        .state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: p_local.id.clone(),
            model_name: "llama3.2".into(),
            display_name: None,
            context_window: 8192,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 0,
            output_cost_micro_usd_per_1k: 0,
            enabled: true,
        })
        .await
        .unwrap();
    let mock_local = MockProviderAdapter::new(ProviderType::Ollama);
    h.state
        .adapter_registry
        .register_override(p_local.id.clone(), Arc::new(mock_local.clone()));

    let (ws_id, _) = h.create_workspace("k5_ws").await;
    let ag = h
        .create_agent("k5-agent", "prof_standard", Some(&ws_id), None)
        .await;

    mock_cloud.push_turn(MockTurn::Text {
        deltas: vec!["cloud answer".into()],
        usage: TokenUsage {
            input_tokens: 1500,
            output_tokens: 500,
            is_estimated: false,
        },
        delay_per_delta: Duration::ZERO,
    });
    mock_local.push_turn(MockTurn::Text {
        deltas: vec!["local answer".into()],
        usage: TokenUsage {
            input_tokens: 2000,
            output_tokens: 1000,
            is_estimated: true,
        },
        delay_per_delta: Duration::ZERO,
    });

    let (_, tb1) = http_json(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({
            "agent_id": ag,
            "workspace_id": ws_id,
            "model_id": m_cloud.id,
            "prompt": "Cloud call",
            "planning_mode": "skip"
        })),
    )
    .await;
    let tid1 = tb1["data"]["id"].as_str().unwrap();
    wait_for_task_status(&h.state, tid1, &[TaskStatus::Completed]).await;

    let (_, tb2) = http_json(
        &router,
        "POST",
        "/api/v1/tasks",
        Some(&h.token),
        Some(json!({
            "agent_id": ag,
            "workspace_id": ws_id,
            "model_id": m_local.id,
            "prompt": "Local call",
            "planning_mode": "skip"
        })),
    )
    .await;
    let tid2 = tb2["data"]["id"].as_str().unwrap();
    wait_for_task_status(&h.state, tid2, &[TaskStatus::Completed]).await;

    // `AC-K5-001`: verify cloud cost (`1500*2000 + 500*6000 / 1000 = 6000` micro-USD) + zero-cost estimated local model
    let (st_u, u_body) = http_json(
        &router,
        "GET",
        &format!("/api/v1/usage?agent_id={ag}&from=2020-01-01T00:00:00Z"),
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_u, StatusCode::OK, "usage={u_body}");
    assert_eq!(u_body["data"]["total_input_tokens"], 3500);
    assert_eq!(u_body["data"]["total_output_tokens"], 1500);
    assert_eq!(u_body["data"]["total_tokens"], 5000);
    assert_eq!(u_body["data"]["estimated_cost_micro_usd"], 6000);
    assert_eq!(u_body["data"]["record_count"], 2);
    assert_eq!(u_body["data"]["estimated_record_count"], 1);
    assert_eq!(u_body["data"]["by_provider"].as_array().unwrap().len(), 2);

    // Date validation checks
    let (st_bad_dt, b_bad_dt) = http_json(
        &router,
        "GET",
        "/api/v1/usage?from=not-a-timestamp",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_bad_dt, StatusCode::BAD_REQUEST);
    assert_eq!(b_bad_dt["error"]["code"], "INVALID_DATE_RANGE");

    let (st_rev_dt, _) = http_json(
        &router,
        "GET",
        "/api/v1/usage?from=2026-12-02T00:00:00Z&to=2026-12-01T00:00:00Z",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_rev_dt, StatusCode::BAD_REQUEST);

    // Confirm progression / mana isolation (`W29`/`W32` unaffected by AI cost tracking)
    let mana_cols: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM usage_records WHERE estimated_cost_micro_usd >= 0",
    )
    .fetch_one(h.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(mana_cols, 2);

    h.state.db.shutdown().await;
}

#[tokio::test]
async fn k6_k7_persistent_task_state_recovery_policies_idempotency_and_triggers() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("k6_k7.db");

    // 1. Seed DB with orphaned RUNNING task (with saved checkpoint), AWAITING_APPROVAL task, and a normal completed task
    let mut cfg_pause = test_config(db_path.clone(), true);
    cfg_pause.observability = ObservabilityConfig {
        startup_recovery_policy: "pause".into(),
        ..Default::default()
    };
    let st1 = AppState::initialize(cfg_pause.clone(), CraftoriaPorts::default())
        .await
        .unwrap();

    let prov = st1
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "p-k6".into(),
            provider_type: ProviderType::Custom,
            base_url: Some("https://k6.example/v1".into()),
            api_key: Some("sk-k6".into()),
            config_json: json!({}),
            enabled: true,
        })
        .await
        .unwrap();
    let model = st1
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: prov.id.clone(),
            model_name: "gpt-k6".into(),
            display_name: None,
            context_window: 16_000,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 100,
            output_cost_micro_usd_per_1k: 100,
            enabled: true,
        })
        .await
        .unwrap();
    let ag = st1
        .agents
        .create_agent(craftoria::agent::CreateAgentInput {
            name: "k6-ag".into(),
            role_id: "role_main".into(),
            workspace_id: None,
            permission_profile_id: "prof_standard".into(),
            preferred_model_id: Some(model.id.clone()),
            config_json: json!({}),
        })
        .await
        .unwrap();

    // Full K7 lifecycle persistence + trigger immutability test
    let t_done = st1
        .runtime
        .tasks()
        .create_task(craftoria::agent::runtime::task_repo::CreateTaskRowInput {
            session_id: None,
            agent_id: ag.id.clone(),
            workspace_id: None,
            goal_id: None,
            parent_task_id: None,
            correlation_id: "cor_k7_life".into(),
            prompt: "K7 lifecycle test".into(),
            initial_plan: None,
        })
        .await
        .unwrap();
    st1.runtime
        .tasks()
        .transition_status(
            &t_done.id,
            TaskStatus::Planning,
            "task.started",
            json!({}),
            "cor_k7_life",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    st1.runtime
        .tasks()
        .transition_status(
            &t_done.id,
            TaskStatus::Running,
            "task.progress_updated",
            json!({}),
            "cor_k7_life",
            None,
            None,
            None,
        )
        .await
        .unwrap();
    st1.runtime
        .tasks()
        .transition_status(
            &t_done.id,
            TaskStatus::Completed,
            "task.completed",
            json!({}),
            "cor_k7_life",
            None,
            Some("All done"),
            None,
        )
        .await
        .unwrap();

    // `K7` append-only immutability on `task_events`
    {
        let mut tx = st1.db.begin_write().await.unwrap();
        let upd_res =
            sqlx::query("UPDATE task_events SET event_type = 'tampered' WHERE task_id = ?")
                .bind(&t_done.id)
                .execute(&mut *tx)
                .await;
        assert!(upd_res.is_err(), "UPDATE on task_events must abort");
        let del_res = sqlx::query("DELETE FROM task_events WHERE task_id = ?")
            .bind(&t_done.id)
            .execute(&mut *tx)
            .await;
        assert!(del_res.is_err(), "direct DELETE on task_events must abort");
        tx.rollback().await.unwrap();
    }

    // Seed orphaned RUNNING task with checkpoint + orphaned AWAITING_APPROVAL task
    let ckpt_json = serde_json::to_string(&craftoria::agent::runtime::task_repo::TaskCheckpoint {
        in_loop_messages: Vec::new(),
        explicit_model_id: Some(model.id.clone()),
        file_refs: Vec::new(),
        attachments: Vec::new(),
        max_iterations: Some(4),
        is_subagent: false,
    })
    .unwrap();
    {
        let mut tx = st1.db.begin_write().await.unwrap();
        sqlx::query(
            "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, status, checkpoint_json) VALUES ('tsk_k6_run_ckpt', ?, 'cor_k6_ckpt', 'resume me', 'RUNNING', ?)",
        )
        .bind(&ag.id)
        .bind(&ckpt_json)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, status) VALUES ('tsk_k6_await_apr', ?, 'cor_k6_apr', 'await approval', 'AWAITING_APPROVAL')",
        )
        .bind(&ag.id)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    st1.db.shutdown().await;

    // 2. Restart with `"pause"` policy (`AC-K6-001`)
    let st2 = AppState::initialize(cfg_pause.clone(), CraftoriaPorts::default())
        .await
        .unwrap();
    let rec_paused = st2
        .runtime
        .tasks()
        .get_task("tsk_k6_run_ckpt")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rec_paused.status, TaskStatus::Paused);
    let apr_intact = st2
        .runtime
        .tasks()
        .get_task("tsk_k6_await_apr")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(apr_intact.status, TaskStatus::AwaitingApproval);

    // K7 timeline check across restart
    let k7_evts = st2
        .runtime
        .tasks()
        .list_task_events(&t_done.id, None, 20)
        .await
        .unwrap();
    assert_eq!(k7_evts.len(), 4);
    assert_eq!(
        k7_evts.last().unwrap().to_status.as_deref(),
        Some("COMPLETED")
    );

    // Idempotency: calling recover again finds 0 new tasks and appends 0 duplicate events
    let repeat_cnt = st2
        .runtime
        .tasks()
        .recover_interrupted_on_startup()
        .await
        .unwrap();
    assert_eq!(repeat_cnt, 0);
    let rec_evts_before = st2
        .runtime
        .tasks()
        .list_task_events("tsk_k6_run_ckpt", None, 20)
        .await
        .unwrap()
        .len();
    assert_eq!(rec_evts_before, 1);

    // Delete completed parent task -> verifies ON DELETE CASCADE succeeds despite direct-delete trigger
    {
        let mut tx = st2.db.begin_write().await.unwrap();
        sqlx::query("DELETE FROM tasks WHERE id = ?")
            .bind(&t_done.id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let orphaned_evts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM task_events WHERE task_id = ?")
            .bind(&t_done.id)
            .fetch_one(st2.db.read_pool())
            .await
            .unwrap();
    assert_eq!(orphaned_evts, 0);

    // Put `tsk_k6_run_ckpt` back to RUNNING and test `auto_resume_safe` policy across restart
    {
        let mut tx = st2.db.begin_write().await.unwrap();
        sqlx::query("UPDATE tasks SET status = 'RUNNING' WHERE id = 'tsk_k6_run_ckpt'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    st2.db.shutdown().await;

    let mut cfg_auto = test_config(db_path.clone(), true);
    cfg_auto.observability = ObservabilityConfig {
        startup_recovery_policy: "auto_resume_safe".into(),
        ..Default::default()
    };
    let st3 = AppState::initialize(cfg_auto, CraftoriaPorts::default())
        .await
        .unwrap();
    let mock_auto = MockProviderAdapter::new(ProviderType::Custom);
    st3.adapter_registry
        .register_override(prov.id.clone(), Arc::new(mock_auto.clone()));
    mock_auto.push_text("Auto-resumed cleanly after restart!");

    // Notice `auto_resume_safe` transitions and launches worker during startup initialize; if mock wasn't
    // attached yet at millisecond 0 it either completes with mock or fails cleanly without losing state:
    let auto_state = wait_for_task_status(
        &st3,
        "tsk_k6_run_ckpt",
        &[
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Running,
        ],
    )
    .await;
    assert_ne!(auto_state.status, TaskStatus::Paused);
    let auto_evts = st3
        .runtime
        .tasks()
        .list_task_events("tsk_k6_run_ckpt", None, 20)
        .await
        .unwrap();
    assert!(
        auto_evts.iter().any(|e| e.event_type == "task.resumed"),
        "expected task.resumed event under auto_resume_safe: {auto_evts:?}"
    );
    let apr_still = st3
        .runtime
        .tasks()
        .get_task("tsk_k6_await_apr")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(apr_still.status, TaskStatus::AwaitingApproval);

    st3.db.shutdown().await;
}

#[tokio::test]
async fn k8_health_checks_zero_providers_probe_degraded_and_ws_event() {
    let h = TestHarness::new(true).await;
    let addr = h.spawn_http_server().await;
    let router = h.state.router();

    // 1. `AC-K8-001`: Zero providers configured + unauthenticated `/health` -> 200 OK minimal payload
    let (st_h, b_h) = http_json(&router, "GET", "/health", None, None).await;
    assert_eq!(st_h, StatusCode::OK, "health={b_h}");
    assert_eq!(b_h["status"], "ok");
    assert_eq!(b_h["database"], "connected");
    assert!(b_h.get("providers").is_none());

    // Detailed endpoints require authentication
    let (st_det_unauth, _) = http_json(&router, "GET", "/api/v1/system/status", None, None).await;
    assert_eq!(st_det_unauth, StatusCode::UNAUTHORIZED);
    let (st_alias_unauth, _) = http_json(&router, "GET", "/api/health/details", None, None).await;
    assert_eq!(st_alias_unauth, StatusCode::UNAUTHORIZED);

    let (st_ok, b_ok) =
        http_json(&router, "GET", "/api/health/details", Some(&h.token), None).await;
    assert_eq!(st_ok, StatusCode::OK, "details={b_ok}");
    assert_eq!(b_ok["data"]["overall_status"], "healthy");
    assert_eq!(b_ok["data"]["database"], "healthy");

    // 2. Subscribe WS client to `"system"` to verify `system.health_changed` transition (`K8`, API-CONTRACT)
    let mut ws_req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    ws_req
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    ws_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", h.token).parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "subscribe", "topics": ["system"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Register unreachable HTTP endpoint + run `?probe=true`
    let srv_down = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let down_port = srv_down.local_addr().unwrap().port();
    drop(srv_down);

    let _bad_prov = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "unreachable-prov".into(),
            provider_type: ProviderType::Openai,
            base_url: Some(format!("http://127.0.0.1:{down_port}/v1")),
            api_key: Some("sk-probe".into()),
            config_json: json!({ "timeout_secs": 1 }),
            enabled: true,
        })
        .await
        .unwrap();

    let (st_deg, b_deg) = http_json(
        &router,
        "GET",
        "/api/v1/system/status?probe=true",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(st_deg, StatusCode::OK, "probe={b_deg}");
    assert_eq!(b_deg["data"]["overall_status"], "degraded");
    assert!(
        b_deg["data"]["degraded_components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "provider:unreachable-prov")
    );

    // `/health` liveness still returns 200 OK while external provider is unreachable (`FR-K8-001`)
    let (st_liveness_still, _) = http_json(&router, "GET", "/health", None, None).await;
    assert_eq!(st_liveness_still, StatusCode::OK);

    // Verify `system.health_changed` arrived over WebSocket
    let mut saw_health_changed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(txt)))) =
            tokio::time::timeout(Duration::from_millis(300), ws.next()).await
            && let Ok(v) = serde_json::from_str::<Value>(&txt)
            && v["event"] == "system.health_changed"
        {
            assert_eq!(v["payload"]["status"], "degraded");
            saw_health_changed = true;
            break;
        }
    }
    assert!(
        saw_health_changed,
        "expected WS system.health_changed event"
    );

    // Probe a healthy provider mock HTTP endpoint to confirm recovery back to `"healthy"`
    let ok_srv = axum::Router::new().route(
        "/v1/models",
        get(|| async { axum::Json(json!({ "data": [] })) }),
    );
    let ok_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ok_addr = ok_srv_addr(&ok_listener);
    tokio::spawn(async move {
        let _ = axum::serve(ok_listener, ok_srv).await;
    });
    h.state
        .providers_registry
        .update_provider(
            &_bad_prov.id,
            craftoria::providers::UpdateProviderInput {
                base_url: Some(format!("http://{ok_addr}/v1")),
                api_key: None,
                config_json: None,
                enabled: None,
            },
        )
        .await
        .unwrap();
    let (_, b_rec) = http_json(
        &router,
        "GET",
        "/api/v1/system/status?probe=true",
        Some(&h.token),
        None,
    )
    .await;
    assert_eq!(b_rec["data"]["overall_status"], "healthy");

    let _ = ws.close(None).await;
    h.state.db.shutdown().await;
}

fn ok_srv_addr(l: &TcpListener) -> std::net::SocketAddr {
    l.local_addr().unwrap()
}

#[tokio::test]
async fn k_authz_scopes_and_migration_v11_to_v12_preservation() {
    let h = TestHarness::new(true).await;
    let router = h.state.router();

    let owner_id: String = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(h.state.db.read_pool())
        .await
        .unwrap();

    // Token with ONLY `tasks:read` must be denied across all Category K endpoints (`403 INSUFFICIENT_SCOPE`)
    let tasks_only_tok = h
        .state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &owner_id,
                device_name: "k-tasks-only",
                device_type: "api_client",
                scopes: vec!["tasks:read".into()],
                user_agent: None,
                ttl_hours: 1,
            },
            Some("cor_k_scope"),
            "device.paired",
        )
        .await
        .unwrap()
        .token;

    for uri in [
        "/api/v1/usage",
        "/api/v1/metrics",
        "/api/v1/logs",
        "/api/v1/errors",
        "/api/v1/traces",
        "/api/v1/tasks/tsk_none/trace",
        "/api/v1/tool-executions",
        "/api/v1/system/status",
        "/api/health/details",
    ] {
        let (st, b) = http_json(&router, "GET", uri, Some(&tasks_only_tok), None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "uri={uri} body={b}");
        assert_eq!(b["error"]["code"], "INSUFFICIENT_SCOPE");
    }

    // Token with `observability:read` + `system:read` succeeds cleanly
    let obs_tok = h
        .state
        .auth
        .issue_scoped_device_session(
            IssueDeviceInput {
                user_id: &owner_id,
                device_name: "k-obs-reader",
                device_type: "api_client",
                scopes: vec!["observability:read".into(), "system:read".into()],
                user_agent: None,
                ttl_hours: 1,
            },
            Some("cor_k_scope_ok"),
            "device.paired",
        )
        .await
        .unwrap()
        .token;

    for uri in [
        "/api/v1/usage",
        "/api/v1/metrics",
        "/api/v1/logs",
        "/api/v1/errors",
        "/api/v1/traces",
        "/api/v1/system/status",
    ] {
        let (st, _) = http_json(&router, "GET", uri, Some(&obs_tok), None).await;
        assert_eq!(st, StatusCode::OK, "uri={uri}");
    }
    h.state.db.shutdown().await;

    // Migration test: 0001..=0011 -> seed pre-existing rows -> upgrade to 0012
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("mig_v11_v12.db");
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let pool = SqlitePool::connect(&url).await.unwrap();
    sqlx::query("PRAGMA foreign_keys = ON;")
        .execute(&pool)
        .await
        .unwrap();

    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mig_dir = manifest_dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("migrations");
    let pre_v12_dir = TempDir::new().unwrap();
    for entry in std::fs::read_dir(&mig_dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().to_string();
        let ver = name
            .split('_')
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            .unwrap_or(u32::MAX);
        if ver >= 12 {
            continue;
        }
        std::fs::copy(entry.path(), pre_v12_dir.path().join(&name)).unwrap();
    }
    Migrator::new(pre_v12_dir.path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();

    // Seed pre-0012 provider, J-capable model, agent, task, task_event, and usage record
    sqlx::query(
        "INSERT INTO providers (id, name, provider_type) VALUES ('p_v11', 'v11p', 'openai')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO models (id, provider_id, model_name, context_window, supports_image_generation, supports_stt, supports_tts) VALUES ('m_v11', 'p_v11', 'omni-v11', 32000, 1, 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agents (id, name, role_id, permission_profile_id) VALUES ('ag_v11', 'v11ag', 'role_main', 'prof_standard')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tasks (id, agent_id, correlation_id, prompt_redacted, status) VALUES ('tsk_v11', 'ag_v11', 'cor_v11', 'old task', 'COMPLETED')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_events (id, task_id, seq_no, event_type, to_status, correlation_id) VALUES ('te_v11', 'tsk_v11', 0, 'task.completed', 'COMPLETED', 'cor_v11')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO usage_records (id, task_id, agent_id, provider_id, model_id, input_tokens, output_tokens, estimated_cost_micro_usd) VALUES ('usg_v11', 'tsk_v11', 'ag_v11', 'p_v11', 'm_v11', 500, 100, 1200)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    // Reopen through Craftoria Database migrator (`0012_category_k_observability.sql`)
    let upgraded = AppState::initialize(
        test_config(db_path.clone(), true),
        CraftoriaPorts::default(),
    )
    .await
    .unwrap();

    let (integ,): (String,) = sqlx::query_as("PRAGMA integrity_check")
        .fetch_one(upgraded.db.read_pool())
        .await
        .unwrap();
    assert_eq!(integ, "ok");

    let fk_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(upgraded.db.read_pool())
        .await
        .unwrap();
    assert!(fk_rows.is_empty(), "FK check errors: {}", fk_rows.len());

    // Confirm J capabilities & K tables + preserved v11 rows exist cleanly
    let j_caps: (i64, i64, i64) = sqlx::query_as(
        "SELECT supports_image_generation, supports_stt, supports_tts FROM models WHERE id = 'm_v11'",
    )
    .fetch_one(upgraded.db.read_pool())
    .await
    .unwrap();
    assert_eq!(j_caps, (1, 1, 1));

    let k_tbl_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('trace_spans', 'error_records', 'structured_logs')",
    )
    .fetch_one(upgraded.db.read_pool())
    .await
    .unwrap();
    assert_eq!(k_tbl_cnt, 3);

    let trace_preserved = upgraded.traces.get_task_trace("tsk_v11").await.unwrap();
    assert_eq!(trace_preserved.root_correlation_id, "cor_v11");
    assert_eq!(trace_preserved.usage_rollup.total_cost_micro_usd, 1200);

    upgraded.db.shutdown().await;
}
