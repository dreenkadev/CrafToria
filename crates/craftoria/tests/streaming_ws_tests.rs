mod common;

use std::time::Duration;

use common::TestHarness;
use craftoria::agent::session::CreateSessionInput;
use craftoria::providers::TokenUsage;
use craftoria::providers::adapters::mock::MockTurn;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[tokio::test]
async fn ac_a8_001_websocket_streaming_deltas_arrive_before_completion() {
    let mut h = TestHarness::new(true).await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-ws", "gpt-ws", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("ws-ag", "prof_restricted", None, Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id,
                workspace_id: None,
                title: Some("WS Streaming".into()),
            },
            "cor_ws",
        )
        .await
        .unwrap();

    let addr = h.spawn_http_server().await;

    // 1. Reject `?token=` in query string (`SECURITY-ARCHITECTURE` 10.3)
    let bad_url = format!("ws://{addr}/api/v1/ws?token={}", h.token);
    assert!(tokio_tungstenite::connect_async(&bad_url).await.is_err());

    // 2. Connect with Bearer header
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", h.token).parse().unwrap(),
    );
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(req)
        .await
        .expect("ws connect");

    ws_stream
        .send(Message::Text(
            serde_json::json!({
                "type": "subscribe",
                "topics": ["tasks", format!("session:{}", session.id)]
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    // Give subscription loop a brief tick to register
    tokio::time::sleep(Duration::from_millis(30)).await;

    mock.push_turn(MockTurn::Text {
        deltas: vec!["Hello ".into(), "streaming ".into(), "world!".into()],
        usage: TokenUsage {
            input_tokens: 10,
            output_tokens: 3,
            is_estimated: false,
        },
        delay_per_delta: Duration::from_millis(25),
    });

    let client = reqwest::Client::new();
    let resp = client
        .post(format!(
            "http://{addr}/api/v1/sessions/{}/messages",
            session.id
        ))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "content": "Say hello slowly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::ACCEPTED);

    let mut events_seen = Vec::new();
    let mut collected_deltas = String::new();

    let collect_res = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(Message::Text(txt))) = ws_stream.next().await {
            let v: serde_json::Value = serde_json::from_str(&txt).unwrap();
            let ev_name = v["event"].as_str().unwrap_or("").to_string();
            if ev_name == "stream.text_delta" {
                collected_deltas.push_str(v["payload"]["delta"].as_str().unwrap_or(""));
            }
            events_seen.push(ev_name.clone());
            if ev_name == "task.completed" {
                break;
            }
        }
    })
    .await;
    assert!(
        collect_res.is_ok(),
        "timed out waiting for WS stream events"
    );

    let start_idx = events_seen
        .iter()
        .position(|e| e == "stream.started")
        .unwrap();
    let first_delta_idx = events_seen
        .iter()
        .position(|e| e == "stream.text_delta")
        .unwrap();
    let stream_done_idx = events_seen
        .iter()
        .position(|e| e == "stream.completed")
        .unwrap();
    let task_done_idx = events_seen
        .iter()
        .position(|e| e == "task.completed")
        .unwrap();

    assert!(start_idx < first_delta_idx);
    assert!(first_delta_idx < stream_done_idx);
    assert!(stream_done_idx < task_done_idx);
    assert_eq!(collected_deltas, "Hello streaming world!");

    // Verify final assembled message persisted in A10
    let (msgs, _) = h
        .state
        .history
        .list_messages(&session.id, None, 20)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].content_redacted, "Hello streaming world!");
}

#[tokio::test]
async fn fr_a8_002_client_disconnect_mid_stream_still_persists_and_openai_sse() {
    let mut h = TestHarness::new(true).await;
    let (_, model_id, mock) = h
        .register_mock_model("mock-sse", "gpt-sse", 16000, true, false, true)
        .await;
    let agent_id = h
        .create_agent("sse-ag", "prof_restricted", None, Some(&model_id))
        .await;
    let session = h
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id,
                workspace_id: None,
                title: None,
            },
            "cor_disc",
        )
        .await
        .unwrap();

    let addr = h.spawn_http_server().await;

    // Connect WS then immediately disconnect mid-stream
    let mut req = format!("ws://{addr}/api/v1/ws")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", h.token).parse().unwrap(),
    );
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(req).await.unwrap();

    mock.push_turn(MockTurn::Text {
        deltas: vec!["Part 1 ".into(), "Part 2".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::from_millis(40),
    });

    let client = reqwest::Client::new();
    let resp = client
        .post(format!(
            "http://{addr}/api/v1/sessions/{}/messages",
            session.id
        ))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "content": "Disconnect test" }))
        .send()
        .await
        .unwrap();
    let body: serde_json::Value = resp.json().await.unwrap();
    let task_id = body["data"]["task_id"].as_str().unwrap();

    // Drop WS immediately!
    let _ = ws_stream.close(None).await;
    drop(ws_stream);

    common::wait_for_task_status(
        &h.state,
        task_id,
        &[craftoria::core::types::TaskStatus::Completed],
    )
    .await;

    let (msgs, _) = h
        .state
        .history
        .list_messages(&session.id, None, 20)
        .await
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].content_redacted, "Part 1 Part 2");

    // Test OpenAI-compatible SSE `/v1/chat/completions` (`L3`, `A8`)
    mock.push_turn(MockTurn::Text {
        deltas: vec!["OpenAI ".into(), "SSE".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });
    let sse_resp = client
        .post(format!("http://{addr}/v1/chat/completions"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({
            "model": model_id,
            "messages": [{ "role": "user", "content": "hi" }],
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), reqwest::StatusCode::OK);
    let sse_text = sse_resp.text().await.unwrap();
    assert!(sse_text.contains("chat.completion.chunk"));
    assert!(sse_text.contains("OpenAI "));
    assert!(sse_text.contains("SSE"));
}
