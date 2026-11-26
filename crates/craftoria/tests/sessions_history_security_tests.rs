mod common;

use common::TestHarness;
use craftoria::agent::history::AppendMessageInput;
use craftoria::core::types::MessageRole;

#[tokio::test]
async fn ac_a9_001_and_ac_a10_001_sessions_and_offline_history_survive_restart() {
    let mut h = TestHarness::new(true).await;
    let agent_id = h
        .create_agent("persist-ag", "prof_standard", None, None)
        .await;
    let addr = h.spawn_http_server().await;
    let client = reqwest::Client::new();

    // Unauthenticated request rejected (`AC-I8-001`)
    let unauth = client
        .get(format!("http://{addr}/api/v1/sessions"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Create Session 1 & Session 2 via REST
    let s1: serde_json::Value = client
        .post(format!("http://{addr}/api/v1/sessions"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "agent_id": agent_id, "title": "Session One" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s1_id = s1["data"]["id"].as_str().unwrap().to_string();

    let s2: serde_json::Value = client
        .post(format!("http://{addr}/api/v1/sessions"))
        .bearer_auth(&h.token)
        .json(&serde_json::json!({ "agent_id": agent_id, "title": "Session Two" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let s2_id = s2["data"]["id"].as_str().unwrap().to_string();

    // Append messages to Session 1 (with zero AI providers configured!)
    for i in 0..3 {
        h.state
            .history
            .append(AppendMessageInput {
                message_id: None,
                session_id: s1_id.clone(),
                task_id: None,
                role: MessageRole::User,
                content: format!("Offline message {i}"),
                attachments_json: None,
                metadata_json: None,
                correlation_id: "cor_off".into(),
            })
            .await
            .unwrap();
    }

    // Restart backend against same SQLite WAL DB (zero AI providers)
    h.reopen(true).await;
    let addr2 = h.spawn_http_server().await;

    // Session 1 and Session 2 remain distinct
    let g1: serde_json::Value = client
        .get(format!("http://{addr2}/api/v1/sessions/{s1_id}"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g1["data"]["title"], "Session One");

    let g2: serde_json::Value = client
        .get(format!("http://{addr2}/api/v1/sessions/{s2_id}"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g2["data"]["title"], "Session Two");

    // Paginated offline history retrieval (`AC-A10-001`)
    let page1: serde_json::Value = client
        .get(format!(
            "http://{addr2}/api/v1/sessions/{s1_id}/messages?limit=2"
        ))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page1["data"].as_array().unwrap().len(), 2);
    let cursor = page1["meta"]["next_cursor"].as_str().unwrap();

    let page2: serde_json::Value = client
        .get(format!(
            "http://{addr2}/api/v1/sessions/{s1_id}/messages?cursor={cursor}&limit=2"
        ))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page2["data"].as_array().unwrap().len(), 1);
    assert_eq!(page2["data"][0]["content_redacted"], "Offline message 2");

    // Session 2 remains empty and isolated
    let s2_msgs: serde_json::Value = client
        .get(format!("http://{addr2}/api/v1/sessions/{s2_id}/messages"))
        .bearer_auth(&h.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(s2_msgs["data"].as_array().unwrap().is_empty());
}
