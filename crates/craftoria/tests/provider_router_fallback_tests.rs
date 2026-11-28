mod common;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::routing::{get, post};
use common::{TestHarness, wait_for_task_status};
use craftoria::agent::runtime::{PlanningMode, SubmitTaskInput};
use craftoria::core::types::{ProviderType, TaskStatus};
use craftoria::providers::adapters::mock::MockTurn;
use craftoria::providers::{
    CreateModelInput, CreateProviderInput, NormalizedChatRequest, ProviderError, ProviderMessage,
    RequiredCapabilities,
};
use tower::ServiceExt;

#[tokio::test]
async fn ac_a6_001_vision_capability_routing_skips_text_only_model() {
    let mut h = TestHarness::new(true).await;
    let (_, text_model_id, _) = h
        .register_mock_model("p-text", "text-only", 8192, true, false, true)
        .await;
    let (_, vision_model_id, _) = h
        .register_mock_model("p-vision", "vision-pro", 32768, true, true, true)
        .await;

    let route = h
        .state
        .provider_router
        .resolve_route(
            Some(&text_model_id),
            None,
            None,
            &RequiredCapabilities {
                vision: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert_eq!(route[0].model.id, vision_model_id);
}

#[tokio::test]
async fn ac_a6_002_offline_no_provider_resilience() {
    let h = TestHarness::new(true).await;
    let app = h.state.router();

    // /health works with zero providers configured (`AC-K8-001`, `AC-A6-002`).
    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let agent_id = h
        .create_agent("offline-ag", "prof_restricted", None, None)
        .await;
    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: None,
            goal_id: None,
            prompt: "Run without provider".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_offline".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done = wait_for_task_status(&h.state, &task.id, &[TaskStatus::Failed]).await;
    assert_eq!(done.status, TaskStatus::Failed);
    assert_eq!(done.error_json.unwrap()["code"], "PROVIDER_UNAVAILABLE");
}

#[tokio::test]
async fn ac_a7_001_002_compatible_fallback_and_exhaustion() {
    let mut h = TestHarness::new(true).await;
    let (_, primary_id, primary_mock) = h
        .register_mock_model("p-primary", "primary-m", 16000, true, true, true)
        .await;
    let (_, text_only_fb_id, _) = h
        .register_mock_model("p-incompat", "text-fb", 16000, true, false, true)
        .await;
    let (_, compat_fb_id, compat_mock) = h
        .register_mock_model("p-compat", "vision-fb", 16000, true, true, true)
        .await;

    // Configure global fallback chain: tries primary -> text_only (must be skipped for vision!) -> compat_fb
    let mut tx = h.state.db.begin_write().await.unwrap();
    sqlx::query("INSERT INTO app_settings (key, value_json) VALUES ('provider_fallback_chain', ?)")
        .bind(serde_json::json!([text_only_fb_id, compat_fb_id]).to_string())
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let agent_id = h
        .create_agent("fb-ag", "prof_restricted", None, Some(&primary_id))
        .await;

    // Primary returns 429 twice (initial + 1 retry)
    primary_mock.push_turn(MockTurn::Error(ProviderError::RateLimited {
        retry_after_ms: Some(5),
        message: "429 busy".into(),
    }));
    primary_mock.push_turn(MockTurn::Error(ProviderError::RateLimited {
        retry_after_ms: Some(5),
        message: "429 still busy".into(),
    }));
    compat_mock.push_text("Completed on compatible fallback!");

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id: agent_id.clone(),
            session_id: None,
            workspace_id: None,
            goal_id: None,
            prompt: "Analyze image".into(),
            file_refs: vec![],
            attachments: vec![craftoria::providers::MediaAttachment {
                attachment_type: "image".into(),
                mime_type: Some("image/png".into()),
                data_or_url: "data:image/png;base64,AAAA".into(),
            }],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_fb".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done = wait_for_task_status(
        &h.state,
        &task.id,
        &[TaskStatus::Completed, TaskStatus::Failed],
    )
    .await;
    assert_eq!(done.status, TaskStatus::Completed);
    assert_eq!(
        done.result_summary.as_deref(),
        Some("Completed on compatible fallback!")
    );

    let events = h
        .state
        .runtime
        .tasks()
        .list_task_events(&task.id, None, 100)
        .await
        .unwrap();
    let fb_evt = events
        .iter()
        .find(|e| e.event_type == "provider.fallback_triggered")
        .expect("fallback logged");
    assert_eq!(fb_evt.payload_json["from_model_id"], primary_id);
    assert_eq!(fb_evt.payload_json["to_model_id"], compat_fb_id);

    // Verify usage recorded in K5 (`AC-K5-001`)
    let usage_cnt: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM usage_records WHERE task_id = ? AND model_id = ?")
            .bind(&task.id)
            .bind(&compat_fb_id)
            .fetch_one(h.state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(usage_cnt.0, 1);

    // Now test AC-A7-002: all providers fail -> task marks FAILED
    primary_mock.push_turn(MockTurn::Error(ProviderError::Timeout("timeout".into())));
    primary_mock.push_turn(MockTurn::Error(ProviderError::Timeout("timeout".into())));
    compat_mock.push_turn(MockTurn::Error(ProviderError::ServerError {
        status: 503,
        message: "down".into(),
    }));
    compat_mock.push_turn(MockTurn::Error(ProviderError::ServerError {
        status: 503,
        message: "down".into(),
    }));

    let task2 = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: None,
            goal_id: None,
            prompt: "Exhaust all".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_fb_fail".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let done2 = wait_for_task_status(&h.state, &task2.id, &[TaskStatus::Failed]).await;
    assert_eq!(done2.status, TaskStatus::Failed);
}

#[tokio::test]
async fn real_http_openai_adapter_and_w42_budget_enforcement() {
    let h = TestHarness::new(true).await;

    // Spin up a real local mock OpenAI-compatible HTTP + SSE server
    let mock_server = Router::new()
        .route(
            "/v1/models",
            get(|| async { axum::Json(serde_json::json!({ "data": [{ "id": "gpt-local" }] })) }),
        )
        .route(
            "/v1/chat/completions",
            post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                let is_stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                if is_stream {
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"HTTP!\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    (
                        StatusCode::OK,
                        [("content-type", "text/event-stream")],
                        sse,
                    )
                        .into_response()
                } else {
                    axum::Json(serde_json::json!({
                        "choices": [{ "message": { "content": "Hello JSON!" }, "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 3 }
                    }))
                    .into_response()
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_server).await;
    });

    let prov = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "local-http-openai".into(),
            provider_type: ProviderType::OpenaiCompatible,
            base_url: Some(format!("http://{addr}/v1")),
            api_key: Some("sk-local-http-key-123456".into()),
            config_json: serde_json::json!({}),
            enabled: true,
        })
        .await
        .unwrap();

    let model = h
        .state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: prov.id.clone(),
            model_name: "gpt-local".into(),
            display_name: None,
            context_window: 8192,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 1000,
            output_cost_micro_usd_per_1k: 2000,
            enabled: true,
        })
        .await
        .unwrap();

    // Test real health check over Reqwest
    let (health, _) = h
        .state
        .provider_router
        .test_provider_health(&prov.id)
        .await
        .unwrap();
    assert_eq!(health, craftoria::core::types::ProviderHealth::Healthy);

    // Test real SSE stream over Reqwest
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let routed = h
        .state
        .fallback_executor
        .execute_with_fallback(
            None,
            None,
            None,
            None,
            "cor_http",
            Some(&model.id),
            None,
            None,
            &RequiredCapabilities::default(),
            NormalizedChatRequest {
                model_name: "gpt-local".into(),
                messages: vec![ProviderMessage {
                    role: craftoria::core::types::MessageRole::User,
                    content: "Hi".into(),
                    tool_call_id: None,
                    tool_calls: vec![],
                    attachments: vec![],
                }],
                tools: vec![],
                temperature: None,
                max_tokens: None,
                stream: true,
            },
            Some(tx),
        )
        .await
        .unwrap();

    assert_eq!(routed.response.content, "Hello HTTP!");
    assert_eq!(routed.response.usage.input_tokens, 12);
    assert_eq!(routed.response.usage.output_tokens, 4);
    assert!(rx.recv().await.is_some());

    // Test W42 Compute Budget blocks when cap reached (`AC-W42-001`)
    let agent_id = h
        .create_agent("budget-ag", "prof_restricted", None, Some(&model.id))
        .await;
    let mut tx_db = h.state.db.begin_write().await.unwrap();
    sqlx::query(
        "INSERT INTO compute_budgets (id, scope_type, scope_id, period, max_tokens, action_on_exceed, enabled) VALUES ('bud_1', 'agent', ?, 'daily', 10, 'pause', 1)",
    )
    .bind(&agent_id)
    .execute(&mut *tx_db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO usage_records (id, agent_id, input_tokens, output_tokens, estimated_cost_micro_usd) VALUES ('usg_seed', ?, 15, 0, 0)",
    )
    .bind(&agent_id)
    .execute(&mut *tx_db)
    .await
    .unwrap();
    tx_db.commit().await.unwrap();

    let task = h
        .state
        .runtime
        .submit_task(SubmitTaskInput {
            agent_id,
            session_id: None,
            workspace_id: None,
            goal_id: None,
            prompt: "Blocked by budget".into(),
            file_refs: vec![],
            attachments: vec![],
            explicit_model_id: None,
            planning_mode: PlanningMode::Skip,
            initial_plan: None,
            max_iterations: None,
            correlation_id: "cor_w42".into(),
            is_subagent: false,
        })
        .await
        .unwrap();

    let paused = wait_for_task_status(&h.state, &task.id, &[TaskStatus::Paused]).await;
    assert_eq!(paused.status, TaskStatus::Paused);
}

#[tokio::test]
async fn real_http_anthropic_and_ollama_adapters() {
    let h = TestHarness::new(true).await;

    let mock_srv = Router::new()
        .route(
            "/v1/messages",
            post(|axum::Json(body): axum::Json<serde_json::Value>| async move {
                let is_stream = body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false);
                if is_stream {
                    let sse = concat!(
                        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":8}}}\n\n",
                        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Claude \"}}\n\n",
                        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"SSE\"}}\n\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    );
                    (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
                } else {
                    axum::Json(serde_json::json!({
                        "content": [{ "type": "text", "text": "Claude JSON" }],
                        "stop_reason": "end_turn",
                        "usage": { "input_tokens": 5, "output_tokens": 2 }
                    }))
                    .into_response()
                }
            }),
        )
        .route(
            "/api/chat",
            post(|| async {
                let ndjson = concat!(
                    "{\"message\":{\"content\":\"Llama \"},\"done\":false}\n",
                    "{\"message\":{\"content\":\"NDJSON\"},\"done\":true,\"prompt_eval_count\":7,\"eval_count\":3}\n"
                );
                (StatusCode::OK, [("content-type", "application/x-ndjson")], ndjson).into_response()
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_srv).await;
    });

    let anth_prov = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "http-anthropic".into(),
            provider_type: ProviderType::Anthropic,
            base_url: Some(format!("http://{addr}")),
            api_key: Some("sk-ant-test-key-123456".into()),
            config_json: serde_json::json!({}),
            enabled: true,
        })
        .await
        .unwrap();
    let anth_model = h
        .state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: anth_prov.id,
            model_name: "claude-test".into(),
            display_name: None,
            context_window: 100_000,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: true,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 0,
            output_cost_micro_usd_per_1k: 0,
            enabled: true,
        })
        .await
        .unwrap();

    let (tx1, _rx1) = tokio::sync::mpsc::channel(16);
    let anth_res = h
        .state
        .fallback_executor
        .execute_with_fallback(
            None,
            None,
            None,
            None,
            "cor_anth",
            Some(&anth_model.id),
            None,
            None,
            &RequiredCapabilities::default(),
            NormalizedChatRequest {
                model_name: "claude-test".into(),
                messages: vec![ProviderMessage {
                    role: craftoria::core::types::MessageRole::User,
                    content: "Hi".into(),
                    tool_call_id: None,
                    tool_calls: vec![],
                    attachments: vec![],
                }],
                tools: vec![],
                temperature: None,
                max_tokens: None,
                stream: true,
            },
            Some(tx1),
        )
        .await
        .unwrap();
    assert_eq!(anth_res.response.content, "Claude SSE");
    assert_eq!(anth_res.response.usage.input_tokens, 8);

    let oll_prov = h
        .state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "http-ollama".into(),
            provider_type: ProviderType::Ollama,
            base_url: Some(format!("http://{addr}")),
            api_key: None,
            config_json: serde_json::json!({}),
            enabled: true,
        })
        .await
        .unwrap();
    let oll_model = h
        .state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: oll_prov.id,
            model_name: "llama3".into(),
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

    let (tx2, _rx2) = tokio::sync::mpsc::channel(16);
    let oll_res = h
        .state
        .fallback_executor
        .execute_with_fallback(
            None,
            None,
            None,
            None,
            "cor_oll",
            Some(&oll_model.id),
            None,
            None,
            &RequiredCapabilities::default(),
            NormalizedChatRequest {
                model_name: "llama3".into(),
                messages: vec![ProviderMessage {
                    role: craftoria::core::types::MessageRole::User,
                    content: "Hi".into(),
                    tool_call_id: None,
                    tool_calls: vec![],
                    attachments: vec![],
                }],
                tools: vec![],
                temperature: None,
                max_tokens: None,
                stream: true,
            },
            Some(tx2),
        )
        .await
        .unwrap();
    assert_eq!(oll_res.response.content, "Llama NDJSON");
    assert_eq!(oll_res.response.usage.input_tokens, 7);
    assert_eq!(oll_res.response.usage.output_tokens, 3);
}

use axum::response::IntoResponse;
