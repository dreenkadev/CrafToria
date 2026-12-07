mod common;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as AxPath, State as AxState, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use craftoria::agent::domain::CreateAgentInput;
use craftoria::agent::session::CreateSessionInput;
use craftoria::channels::{ChannelConnectionRecord, TelegramAdapter};
use craftoria::core::config::AppConfig;
use craftoria::core::types::{ProviderType, RiskTier};
use craftoria::events::EventEnvelope;
use craftoria::providers::adapters::mock::{MockProviderAdapter, MockTurn};
use craftoria::providers::{CreateModelInput, CreateProviderInput, TokenUsage};
use craftoria::security::approvals::CreateToolApprovalInput;
use craftoria::security::redaction::SecretRedactor;
use craftoria::{AppState, CraftoriaPorts};
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use reqwest::Client;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::Sha256;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

type HmacSha256 = Hmac<Sha256>;

struct CustomHarness {
    _temp_dir: TempDir,
    db_path: PathBuf,
    state: Arc<AppState>,
    token: String,
    addr: SocketAddr,
}

async fn spawn_custom_harness(
    configure: impl FnOnce(&mut AppConfig, &std::path::Path),
) -> CustomHarness {
    let temp_dir = TempDir::new().expect("tempdir");
    let db_path = temp_dir.path().join("h_test.db");
    let mut cfg = common::test_config(db_path.clone(), true);
    configure(&mut cfg, temp_dir.path());

    let state = AppState::initialize(cfg, CraftoriaPorts::default())
        .await
        .expect("init AppState");

    let user_id = state
        .auth
        .ensure_owner_user("owner", "StrongPass!234")
        .await
        .expect("owner user");
    let (token, _, _) = state
        .auth
        .issue_device_session(&user_id, "owner-admin", "api_client", 24)
        .await
        .expect("owner session");

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = state.router();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    CustomHarness {
        _temp_dir: temp_dir,
        db_path,
        state,
        token,
        addr,
    }
}

async fn setup_mock_model(state: &Arc<AppState>) -> (String, MockProviderAdapter) {
    let prov = state
        .providers_registry
        .create_provider(CreateProviderInput {
            name: "mock-h".to_string(),
            provider_type: ProviderType::Custom,
            base_url: Some("https://mock.craftoria.local/v1".to_string()),
            api_key: Some("sk-mock-h-secret-999".to_string()),
            config_json: json!({}),
            enabled: true,
        })
        .await
        .expect("provider");
    let model = state
        .providers_registry
        .register_model(CreateModelInput {
            provider_id: prov.id.clone(),
            model_name: "mock-model-h".to_string(),
            display_name: Some("Mock Model H".to_string()),
            context_window: 32_768,
            supports_streaming: true,
            supports_tools: true,
            supports_vision: false,
            supports_audio: false,
            input_cost_micro_usd_per_1k: 100,
            output_cost_micro_usd_per_1k: 200,
            enabled: true,
        })
        .await
        .expect("model");
    let mock = MockProviderAdapter::new(ProviderType::Custom);
    state
        .adapter_registry
        .register_override(prov.id.clone(), Arc::new(mock.clone()));
    (model.id, mock)
}

async fn create_default_agent(state: &Arc<AppState>, model_id: &str) -> String {
    state
        .agents
        .create_agent(CreateAgentInput {
            name: "CommsAgent".to_string(),
            role_id: "role_main".to_string(),
            workspace_id: None,
            permission_profile_id: "prof_standard".to_string(),
            preferred_model_id: Some(model_id.to_string()),
            config_json: json!({}),
        })
        .await
        .expect("create agent")
        .id
}

#[derive(Clone, Default)]
struct MockChannelServerState {
    requests: Arc<Mutex<Vec<(String, String, Option<String>, Value)>>>,
    fail_send: Arc<Mutex<bool>>,
}

async fn spawn_mock_channel_http_server(fail_send: bool) -> (SocketAddr, MockChannelServerState) {
    let st = MockChannelServerState {
        requests: Arc::new(Mutex::new(Vec::new())),
        fail_send: Arc::new(Mutex::new(fail_send)),
    };

    let router = Router::new()
        .route(
            "/bot{token}/{method}",
            get(
                |AxPath((_tok, method)): AxPath<(String, String)>,
                 AxState(s): AxState<MockChannelServerState>| async move {
                    if method == "getMe" {
                        return (
                            StatusCode::OK,
                            Json(json!({ "ok": true, "result": { "id": 123, "username": "craftoria_bot" } })),
                        )
                            .into_response();
                    }
                    if method == "getUpdates" {
                        s.requests.lock().unwrap().push((
                            "GET".into(),
                            format!("/getUpdates"),
                            None,
                            json!({}),
                        ));
                        return (
                            StatusCode::OK,
                            Json(json!({
                                "ok": true,
                                "result": [{
                                    "update_id": 5001,
                                    "message": {
                                        "message_id": 77,
                                        "from": { "id": 9001, "username": "tg_poller" },
                                        "chat": { "id": 9001 },
                                        "text": "Polled update check"
                                    }
                                }]
                            })),
                        )
                            .into_response();
                    }
                    (StatusCode::NOT_FOUND, Json(json!({ "ok": false }))).into_response()
                },
            )
            .post(
                |AxPath((_tok, method)): AxPath<(String, String)>,
                 AxState(s): AxState<MockChannelServerState>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    s.requests.lock().unwrap().push((
                        "POST".into(),
                        format!("/{method}"),
                        auth,
                        body,
                    ));
                    if *s.fail_send.lock().unwrap() {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "ok": false, "description": "mock error" })),
                        )
                            .into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(json!({ "ok": true, "result": { "message_id": 888 } })),
                    )
                        .into_response()
                },
            ),
        )
        .route(
            "/users/@me",
            get(|| async {
                (
                    StatusCode::OK,
                    Json(json!({ "id": "bot_1", "username": "craftoria-discord" })),
                )
            }),
        )
        .route(
            "/channels/{cid}/messages",
            post(
                |AxPath(cid): AxPath<String>,
                 AxState(s): AxState<MockChannelServerState>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    s.requests.lock().unwrap().push((
                        "POST".into(),
                        format!("/channels/{cid}/messages"),
                        auth,
                        body,
                    ));
                    (
                        StatusCode::OK,
                        Json(json!({ "id": "disc_msg_out_1" })),
                    )
                        .into_response()
                },
            ),
        )
        .route(
            "/{phone_id}",
            get(|AxPath(phone_id): AxPath<String>| async move {
                (
                    StatusCode::OK,
                    Json(json!({ "id": phone_id, "verified_name": "CrafToria Business" })),
                )
            }),
        )
        .route(
            "/{phone_id}/messages",
            post(
                |AxPath(phone_id): AxPath<String>,
                 AxState(s): AxState<MockChannelServerState>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    s.requests.lock().unwrap().push((
                        "POST".into(),
                        format!("/{phone_id}/messages"),
                        auth,
                        body,
                    ));
                    (
                        StatusCode::OK,
                        Json(json!({ "messages": [{ "id": "wamid.out.1" }] })),
                    )
                        .into_response()
                },
            ),
        )
        .with_state(st.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("mock addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, st)
}

fn sign_hmac_hex(secret: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac");
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[tokio::test]
async fn h3_gateway_auth_scopes_malformed_json_rate_limits_and_security_headers() {
    let ch = spawn_custom_harness(|cfg, _| {
        cfg.server.api_rate_limit_burst = 6;
        cfg.server.api_rate_limit_per_min = 60;
        cfg.server.login_rate_limit_burst = 3;
        cfg.server.login_rate_limit_per_min = 60;
    })
    .await;

    let client = Client::new();
    let base = format!("http://{}", ch.addr);

    // 1. `/health` unauthenticated + Gateway security headers (`H3`)
    let health_resp = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health_resp.status(), StatusCode::OK);
    assert_eq!(
        health_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        health_resp
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert!(
        health_resp
            .headers()
            .contains_key("content-security-policy")
    );

    // 2. Unauthenticated API rejected `401`
    let unauth = client
        .get(format!("{base}/api/v1/system/status"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 3. `I9` scoped token enforcement across gateway endpoints (`403 FORBIDDEN`)
    let dev_resp: Value = client
        .post(format!("{base}/api/v1/devices"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "name": "readonly-sessions",
            "device_type": "api_client",
            "scopes": ["sessions:read"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let limited_tok = dev_resp["data"]["token"].as_str().unwrap().to_string();

    let forbidden = client
        .get(format!("{base}/api/v1/system/status"))
        .bearer_auth(&limited_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    let allowed = client
        .get(format!("{base}/api/v1/sessions"))
        .bearer_auth(&limited_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);

    // 4. Malformed JSON -> `400 INVALID_JSON` CrafToria error envelope
    let malformed = client
        .post(format!("{base}/api/v1/auth/login"))
        .header("content-type", "application/json")
        .body("{not json")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    let malformed_json: Value = malformed.json().await.unwrap();
    assert_eq!(malformed_json["error"]["code"], "INVALID_JSON");

    // 5. Browser login sets HttpOnly cookie and hides plaintext token
    let login_ok = client
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({
            "username": "owner",
            "password": "StrongPass!234",
            "device_name": "Browser UI",
            "device_type": "browser"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_ok.status(), StatusCode::OK);
    let cookie_hdr = login_ok
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(cookie_hdr.contains("craftoria_session="));
    assert!(cookie_hdr.contains("HttpOnly"));
    let login_body: Value = login_ok.json().await.unwrap();
    assert!(login_body["data"].get("token").is_none());

    // 6. Brute-force wrong password hits login rate limit (`429`) + `Retry-After`
    let mut hit_429 = false;
    for _ in 0..8 {
        let r = client
            .post(format!("{base}/api/v1/auth/login"))
            .header("x-forwarded-for", "203.0.113.10")
            .json(&json!({
                "username": "owner",
                "password": "wrong-password"
            }))
            .send()
            .await
            .unwrap();
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            assert!(r.headers().contains_key("retry-after"));
            hit_429 = true;
            break;
        }
    }
    assert!(hit_429, "expected login brute force protection 429");

    // 7. API global burst rate limiting -> `429 RATE_LIMITED`
    let mut hit_api_429 = false;
    for _ in 0..12 {
        let r = client
            .get(format!("{base}/api/v1/sessions"))
            .header("x-forwarded-for", "198.51.100.77")
            .bearer_auth(&ch.token)
            .send()
            .await
            .unwrap();
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            hit_api_429 = true;
            break;
        }
    }
    assert!(hit_api_429, "expected API burst rate limit 429");
}

#[tokio::test]
async fn h10_device_pairing_code_scopes_and_immediate_ws_revocation() {
    let ch = spawn_custom_harness(|_, _| {}).await;
    let client = Client::new();
    let base = format!("http://{}", ch.addr);

    // 1. Issue single-use pairing code
    let pair_issue: Value = client
        .post(format!("{base}/api/v1/devices/pairing-codes"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "device_name": "Field CLI",
            "device_type": "cli",
            "scopes": ["sessions:read", "tasks:read", "notifications:read"],
            "ttl_secs": 300
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = pair_issue["data"]["code"].as_str().unwrap().to_string();
    let code_id = pair_issue["data"]["id"].as_str().unwrap().to_string();
    assert!(code.starts_with("cpair_") && code.len() == 38);

    // Ensure pairing code is stored hashed (`I4`/`H10`)
    let stored_hash: String =
        sqlx::query_scalar("SELECT code_hash FROM device_pairing_codes WHERE id = ?")
            .bind(&code_id)
            .fetch_one(ch.state.db.read_pool())
            .await
            .unwrap();
    assert_ne!(stored_hash, code);
    assert!(!stored_hash.contains(&code));

    // 2. Redeem pairing code once; reject second redemption
    let redeem = client
        .post(format!("{base}/api/v1/devices/pair"))
        .json(&json!({
            "code": code,
            "device_name": "Paired CLI",
            "device_type": "cli"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem.status(), StatusCode::OK);
    let redeem_json: Value = redeem.json().await.unwrap();
    let dev_token = redeem_json["data"]["token"].as_str().unwrap().to_string();
    let dev_id = redeem_json["data"]["device"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(dev_token.starts_with("crft_"));

    let reuse = client
        .post(format!("{base}/api/v1/devices/pair"))
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert!(reuse.status().is_client_error());

    // Ensure bearer token is stored hashed in `devices` & `auth_sessions`
    let db_dev_hash: String = sqlx::query_scalar("SELECT token_hash FROM devices WHERE id = ?")
        .bind(&dev_id)
        .fetch_one(ch.state.db.read_pool())
        .await
        .unwrap();
    assert_ne!(db_dev_hash, dev_token);

    // 3. Connect WS with paired device token and verify initial subscribe
    let mut ws_req = format!("ws://{}/api/v1/ws", ch.addr)
        .into_client_request()
        .unwrap();
    ws_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {dev_token}").parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "subscribe", "topics": ["tasks"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    // 4. Revoke device -> live WS must close immediately (< 1s) with `4401` + REST fails `401`
    let rev_resp = client
        .post(format!("{base}/api/v1/devices/{dev_id}/revoke"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap();
    assert_eq!(rev_resp.status(), StatusCode::OK);

    let closed_frame = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(msg) = ws.next().await {
            if let Ok(WsMsg::Close(cf)) = msg {
                return cf;
            }
        }
        None
    })
    .await
    .expect("timeout waiting for WS 4401 revocation close");
    let cf = closed_frame.expect("close frame");
    assert_eq!(u16::from(cf.code), 4401);

    let after_revoke = client
        .get(format!("{base}/api/v1/sessions"))
        .bearer_auth(&dev_token)
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn h4_ws_origin_check_token_query_rejection_auth_and_20hz_coalescing() {
    let ch = spawn_custom_harness(|_, _| {}).await;

    // 1. Reject `?token=` in query string
    let q_url = format!("ws://{}/api/v1/ws?token={}", ch.addr, ch.token);
    assert!(tokio_tungstenite::connect_async(&q_url).await.is_err());

    // 2. Reject spoofed cross-origin WebSocket (`CSWSH` protection)
    let mut bad_origin_req = format!("ws://{}/api/v1/ws", ch.addr)
        .into_client_request()
        .unwrap();
    bad_origin_req
        .headers_mut()
        .insert("Origin", "https://evil.example".parse().unwrap());
    bad_origin_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", ch.token).parse().unwrap(),
    );
    assert!(
        tokio_tungstenite::connect_async(bad_origin_req)
            .await
            .is_err()
    );

    // 3. Connect with valid same-origin + post-connect `auth` frame
    let dev_id_res: Value = Client::new()
        .post(format!("http://{}/api/v1/devices", ch.addr))
        .bearer_auth(&ch.token)
        .json(&json!({
            "name": "ws-limited",
            "device_type": "api_client",
            "scopes": ["world:read", "tasks:read"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lim_token = dev_id_res["data"]["token"].as_str().unwrap().to_string();

    let mut ok_req = format!("ws://{}/api/v1/ws", ch.addr)
        .into_client_request()
        .unwrap();
    ok_req
        .headers_mut()
        .insert("Origin", format!("http://{}", ch.addr).parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(ok_req).await.unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "auth", "token": lim_token })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    // 4. Expect error on unauthorized topic (`approvals`) and unauthorized command (`task.cancel`), accept `world`
    ws.send(WsMsg::Text(
        json!({ "type": "subscribe", "topics": ["world", "approvals"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "command", "event": "task.cancel", "payload": { "task_id": "t_x" } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    let mut scope_err_count = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline && scope_err_count < 2 {
        if let Ok(Some(Ok(WsMsg::Text(txt)))) =
            tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "error" && v["payload"]["code"] == "INSUFFICIENT_SCOPE" {
                scope_err_count += 1;
            }
        }
    }
    assert_eq!(
        scope_err_count, 2,
        "expected INSUFFICIENT_SCOPE errors for unauthorized topic and command"
    );

    // 5. Flood 30 rapid `world.agent.moved` events -> verify 20 Hz coalescing preserves latest payload
    for step in 0..30 {
        ch.state.events.publish(EventEnvelope::new(
            "world.agent.moved",
            "world-sim",
            craftoria::core::types::SourceDomain::World,
            "agent_1",
            "corr_w",
            None,
            json!({ "agent_id": "agent_1", "x": step, "y": 5 }),
        ));
    }

    tokio::time::sleep(Duration::from_millis(120)).await;
    let mut world_frames = Vec::new();
    while let Ok(Some(Ok(WsMsg::Text(txt)))) =
        tokio::time::timeout(Duration::from_millis(40), ws.next()).await
    {
        let v: Value = serde_json::from_str(&txt).unwrap();
        if v["event"] == "world.agent.moved" {
            world_frames.push(v);
        }
    }
    assert!(!world_frames.is_empty());
    assert!(
        world_frames.len() <= 5,
        "expected coalesced frames <= 5, got {}",
        world_frames.len()
    );
    assert_eq!(world_frames.last().unwrap()["payload"]["x"], 29);
}

#[tokio::test]
async fn h5_telegram_signed_webhook_polling_chunking_allowlist_and_secret_redaction() {
    let (mock_addr, mock_rec) = spawn_mock_channel_http_server(false).await;
    let ch = spawn_custom_harness(|cfg, _| {
        cfg.channels.allow_private_endpoints = true;
    })
    .await;
    let (model_id, mock_llm) = setup_mock_model(&ch.state).await;
    let agent_id = create_default_agent(&ch.state, &model_id).await;

    let client = Client::new();
    let base = format!("http://{}", ch.addr);
    let tg_base = format!("http://{mock_addr}");
    let bot_secret = "tg-super-secret-xyz987";

    // 1. Create Telegram channel
    let create_res: Value = client
        .post(format!("{base}/api/v1/channels"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "channel_type": "telegram",
            "name": "Owner Telegram",
            "external_chat_id": "55100",
            "default_agent_id": agent_id,
            "bot_token": bot_secret,
            "webhook_secret": "tg-hook-secret",
            "allowlist": ["55100"],
            "config": {
                "mode": "webhook",
                "api_base_url": tg_base,
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = create_res["data"]["id"].as_str().unwrap().to_string();

    // 2. Verify secret redaction (`I4`) in list response
    let list_text = client
        .get(format!("{base}/api/v1/channels"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!list_text.contains(bot_secret));
    assert!(!list_text.contains("tg-hook-secret"));

    // 3. Reject missing/bad webhook secret header
    let bad_sig = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "wrong")
        .json(&json!({ "update_id": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sig.status(), StatusCode::UNAUTHORIZED);

    // 4. Reject non-allowlisted sender even with valid signature (`H5` default-deny)
    let outsider = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "tg-hook-secret")
        .json(&json!({
            "update_id": 10,
            "message": {
                "message_id": 1,
                "from": { "id": 999999, "username": "attacker" },
                "chat": { "id": 999999 },
                "text": "steal secrets"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(outsider.status(), StatusCode::OK);
    let outsider_json: Value = outsider.json().await.unwrap();
    assert_eq!(outsider_json["data"]["accepted"], 0);
    assert_eq!(outsider_json["data"]["rejected"], 1);

    // 5. Valid allowlisted signed webhook message -> executes mock turn & delivers reply to Telegram API
    mock_llm.push_turn(MockTurn::Text {
        deltas: vec!["Telegram reply verified!".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });
    let ok_hook = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "tg-hook-secret")
        .json(&json!({
            "update_id": 11,
            "message": {
                "message_id": 22,
                "from": { "id": 55100, "username": "owner_tg" },
                "chat": { "id": 55100 },
                "text": "Hello CrafToria from Telegram"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_hook.status(), StatusCode::OK);
    let hook_json: Value = ok_hook.json().await.unwrap();
    assert_eq!(hook_json["data"]["accepted"], 1);

    // Wait for async reply delivery to mock Telegram server
    let mut delivered = false;
    for _ in 0..40 {
        let reqs = mock_rec.requests.lock().unwrap().clone();
        if reqs.iter().any(|(_, path, _, body)| {
            path == "/sendMessage"
                && body["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("Telegram reply verified!"))
        }) {
            delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(delivered, "expected Telegram /sendMessage reply delivery");

    // 6. Test explicit >4096 char chunking via `POST /api/v1/channels/{id}/send`
    mock_rec.requests.lock().unwrap().clear();
    let long_msg = "a".repeat(5000);
    let send_res = client
        .post(format!("{base}/api/v1/channels/{chan_id}/send"))
        .bearer_auth(&ch.token)
        .json(&json!({ "text": long_msg }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_res.status(), StatusCode::OK);
    let send_json: Value = send_res.json().await.unwrap();
    assert_eq!(send_json["data"]["delivered_chunks"], 2);
    let sent_chunks: Vec<usize> = mock_rec
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, p, _, _)| p == "/sendMessage")
        .map(|(_, _, _, b)| b["text"].as_str().unwrap().len())
        .collect();
    assert_eq!(sent_chunks, vec![4096, 904]);

    // 7. Test health probe (`getMe`) and `TelegramAdapter::poll_updates`
    let probe: Value = client
        .post(format!("{base}/api/v1/channels/{chan_id}/test"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(probe["data"]["health_status"], "healthy");

    let conn: ChannelConnectionRecord = ch
        .state
        .channels
        .get_channel(&chan_id)
        .await
        .unwrap()
        .unwrap();
    let cfg_poll = craftoria::core::config::ChannelsConfig {
        allow_private_endpoints: true,
        ..Default::default()
    };
    let (next_uid, polled_msgs) = TelegramAdapter
        .poll_updates(&conn, bot_secret, None, &cfg_poll, &SecretRedactor::new())
        .await
        .expect("poll_updates");
    assert_eq!(next_uid, Some(5001));
    assert_eq!(polled_msgs.len(), 1);
    assert_eq!(polled_msgs[0].sender_id, "9001");
}

#[tokio::test]
async fn h6_discord_ed25519_gateway_ws_bot_ignore_and_chunking() {
    let (mock_rest_addr, mock_rest_rec) = spawn_mock_channel_http_server(false).await;

    // Spin up a local mock Discord Gateway WebSocket server
    let gw_seen_identify = Arc::new(Mutex::new(None::<String>));
    let gw_seen_id_clone = gw_seen_identify.clone();
    let gw_router = Router::new().route(
        "/",
        get(move |ws: WebSocketUpgrade| {
            let ident_capture = gw_seen_id_clone.clone();
            async move {
                ws.on_upgrade(move |mut socket| async move {
                    // 1. Send OP 10 Hello
                    let _ = socket
                        .send(axum::extract::ws::Message::Text(
                            json!({ "op": 10, "d": { "heartbeat_interval": 30000 } })
                                .to_string()
                                .into(),
                        ))
                        .await;
                    // 2. Receive OP 2 Identify
                    if let Some(Ok(axum::extract::ws::Message::Text(txt))) = socket.next().await {
                        let v: Value = serde_json::from_str(&txt).unwrap();
                        if v["op"] == 2 {
                            *ident_capture.lock().unwrap() =
                                v["d"]["token"].as_str().map(str::to_string);
                        }
                    }
                    // 3. Emit bot message (must be ignored), non-allowlisted guild message (must be rejected),
                    //    and allowlisted owner message
                    let _ = socket
                        .send(axum::extract::ws::Message::Text(
                            json!({
                                "op": 0, "s": 1, "t": "MESSAGE_CREATE",
                                "d": {
                                    "id": "m_bot", "channel_id": "chan_99", "content": "bot loop",
                                    "author": { "id": "disc_bot", "bot": true }
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    let _ = socket
                        .send(axum::extract::ws::Message::Text(
                            json!({
                                "op": 0, "s": 2, "t": "MESSAGE_CREATE",
                                "d": {
                                    "id": "m_stranger", "channel_id": "chan_99", "content": "stranger hi",
                                    "author": { "id": "disc_stranger", "bot": false }
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    let _ = socket
                        .send(axum::extract::ws::Message::Text(
                            json!({
                                "op": 0, "s": 3, "t": "MESSAGE_CREATE",
                                "d": {
                                    "id": "m_owner", "channel_id": "chan_99", "content": "Hello Discord GW",
                                    "author": { "id": "disc_owner", "username": "owner", "bot": false }
                                }
                            })
                            .to_string()
                            .into(),
                        ))
                        .await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                })
            }
        }),
    );
    let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = gw_listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(gw_listener, gw_router).await;
    });

    // Generate Ed25519 keypair for Discord Interaction signature verification
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pk_hex = hex::encode(keypair.public_key().as_ref());

    let ch = spawn_custom_harness(|cfg, _| {
        cfg.channels.allow_private_endpoints = true;
    })
    .await;
    let (model_id, mock_llm) = setup_mock_model(&ch.state).await;
    let agent_id = create_default_agent(&ch.state, &model_id).await;
    mock_llm.push_turn(MockTurn::Text {
        deltas: vec!["Discord reply from runtime!".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });

    let client = Client::new();
    let base = format!("http://{}", ch.addr);
    let disc_bot_token = "disc-secret-tok-123";

    let create_res: Value = client
        .post(format!("{base}/api/v1/channels"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "channel_type": "discord",
            "name": "Discord Server",
            "external_chat_id": "chan_99",
            "default_agent_id": agent_id,
            "bot_token": disc_bot_token,
            "allowlist": ["disc_owner"],
            "config": {
                "mode": "gateway",
                "api_base_url": format!("http://{mock_rest_addr}"),
                "gateway_url": format!("ws://{gw_addr}/"),
                "discord_public_key_hex": pk_hex,
                "allowed_guild_channel_ids": ["chan_99"]
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = create_res["data"]["id"].as_str().unwrap().to_string();

    // 1. Ed25519 signed Discord Interaction PING & invalid signature check
    let ping_body = br#"{"type":1}"#;
    let ts_str = chrono::Utc::now().timestamp().to_string();
    let ts = ts_str.as_str();
    let mut signed_payload = ts.as_bytes().to_vec();
    signed_payload.extend_from_slice(ping_body);
    let sig_hex = hex::encode(keypair.sign(&signed_payload).as_ref());

    let ping_ok = client
        .post(format!("{base}/webhooks/channels/discord/{chan_id}"))
        .header("x-signature-ed25519", &sig_hex)
        .header("x-signature-timestamp", ts)
        .header("content-type", "application/json")
        .body(ping_body.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(ping_ok.status(), StatusCode::OK);
    let ping_json: Value = ping_ok.json().await.unwrap();
    assert_eq!(ping_json["type"], 1);

    let ping_bad = client
        .post(format!("{base}/webhooks/channels/discord/{chan_id}"))
        .header("x-signature-ed25519", "00".repeat(64))
        .header("x-signature-timestamp", ts)
        .body(ping_body.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(ping_bad.status(), StatusCode::UNAUTHORIZED);

    // 2. Verify Discord Gateway identified & delivered owner reply while ignoring bot & stranger
    let mut disc_delivered = false;
    for _ in 0..50 {
        let reqs = mock_rest_rec.requests.lock().unwrap().clone();
        if reqs.iter().any(|(_, path, auth, body)| {
            path == "/channels/chan_99/messages"
                && auth.as_deref() == Some("Bot disc-secret-tok-123")
                && body["content"]
                    .as_str()
                    .is_some_and(|c| c.contains("Discord reply from runtime!"))
        }) {
            disc_delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        disc_delivered,
        "expected Discord REST reply from Gateway message"
    );
    assert_eq!(
        gw_seen_identify.lock().unwrap().as_deref(),
        Some(disc_bot_token)
    );

    // 3. Verify 2000-char chunking on Discord outbound delivery
    mock_rest_rec.requests.lock().unwrap().clear();
    let send_2500: Value = client
        .post(format!("{base}/api/v1/channels/{chan_id}/send"))
        .bearer_auth(&ch.token)
        .json(&json!({ "text": "d".repeat(2500) }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(send_2500["data"]["delivered_chunks"], 2);
}

#[tokio::test]
async fn h7_whatsapp_hub_challenge_hmac_and_outbound_delivery() {
    let (mock_addr, mock_rec) = spawn_mock_channel_http_server(false).await;
    let ch = spawn_custom_harness(|cfg, _| {
        cfg.channels.allow_private_endpoints = true;
    })
    .await;
    let (model_id, mock_llm) = setup_mock_model(&ch.state).await;
    let agent_id = create_default_agent(&ch.state, &model_id).await;

    let client = Client::new();
    let base = format!("http://{}", ch.addr);
    let wa_secret = "wa-verify-and-app-secret";

    let create_res: Value = client
        .post(format!("{base}/api/v1/channels"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "channel_type": "whatsapp",
            "name": "Owner WhatsApp",
            "external_chat_id": "+15551234567",
            "default_agent_id": agent_id,
            "bot_token": "wa-cloud-access-token",
            "webhook_secret": wa_secret,
            "allowlist": ["15551234567"],
            "config": {
                "mode": "webhook",
                "api_base_url": format!("http://{mock_addr}"),
                "whatsapp_phone_number_id": "987654321"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = create_res["data"]["id"].as_str().unwrap().to_string();

    // 1. Meta GET verification challenge
    let chal_ok = client
        .get(format!(
            "{base}/webhooks/channels/whatsapp/{chan_id}?hub.mode=subscribe&hub.verify_token={wa_secret}&hub.challenge=CHAL_OK_77"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(chal_ok.status(), StatusCode::OK);
    assert_eq!(chal_ok.text().await.unwrap(), "CHAL_OK_77");

    let chal_bad = client
        .get(format!(
            "{base}/webhooks/channels/whatsapp/{chan_id}?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=CHAL"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(chal_bad.status(), StatusCode::FORBIDDEN);

    // 2. HMAC-SHA256 verification + rejection on wrong signature
    let payload = serde_json::to_vec(&json!({
        "entry": [{
            "changes": [{
                "value": {
                    "metadata": { "phone_number_id": "987654321" },
                    "contacts": [{ "profile": { "name": "Owner WA" } }],
                    "messages": [{
                        "from": "+15551234567",
                        "id": "wamid.in.1",
                        "text": { "body": "Hello from WhatsApp" }
                    }]
                }
            }]
        }]
    }))
    .unwrap();
    let sig_hdr = format!("sha256={}", sign_hmac_hex(wa_secret, &payload));

    let bad_hmac = client
        .post(format!("{base}/webhooks/channels/whatsapp/{chan_id}"))
        .header("x-hub-signature-256", "sha256=deadbeef")
        .body(payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(bad_hmac.status(), StatusCode::UNAUTHORIZED);

    mock_llm.push_turn(MockTurn::Text {
        deltas: vec!["WhatsApp ack confirmed!".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });
    let ok_wa = client
        .post(format!("{base}/webhooks/channels/whatsapp/{chan_id}"))
        .header("x-hub-signature-256", &sig_hdr)
        .body(payload)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_wa.status(), StatusCode::OK);

    let mut wa_sent = false;
    for _ in 0..40 {
        let reqs = mock_rec.requests.lock().unwrap().clone();
        if reqs.iter().any(|(_, path, auth, body)| {
            path == "/987654321/messages"
                && auth.as_deref() == Some("Bearer wa-cloud-access-token")
                && body["text"]["body"]
                    .as_str()
                    .is_some_and(|t| t.contains("WhatsApp ack confirmed!"))
        }) {
            wa_sent = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        wa_sent,
        "expected WhatsApp Cloud API POST /987654321/messages"
    );
}

#[tokio::test]
async fn h8_notifications_persistence_filtering_quiet_mode_and_channel_forwarding() {
    let (good_addr, good_rec) = spawn_mock_channel_http_server(false).await;
    let (bad_addr, _) = spawn_mock_channel_http_server(true).await;

    let ch = spawn_custom_harness(|cfg, _| {
        cfg.channels.allow_private_endpoints = true;
    })
    .await;
    let client = Client::new();
    let base = format!("http://{}", ch.addr);

    // Enable failing + working channels and verify failed forwarding never breaks notification persistence
    for (name, chat_id, addr) in [
        ("broken-tg", "101", bad_addr),
        ("good-tg", "102", good_addr),
    ] {
        let r = client
            .post(format!("{base}/api/v1/channels"))
            .bearer_auth(&ch.token)
            .json(&json!({
                "channel_type": "telegram",
                "name": name,
                "external_chat_id": chat_id,
                "bot_token": "tok-fwd-1",
                "allowlist": [chat_id],
                "config": { "mode": "webhook", "api_base_url": format!("http://{addr}") }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
    }

    // Configure quiet_mode=true, channel_forwarding_enabled=true
    let prefs_put = client
        .put(format!("{base}/api/v1/notifications/preferences"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "quiet_mode": true,
            "min_severity": "info",
            "muted_categories": [],
            "channel_forwarding_enabled": true,
            "channel_min_severity": "warning",
            "forward_categories": ["approval", "task"],
            "dedup_window_secs": 0
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(prefs_put.status(), StatusCode::OK);

    // Trigger approval request (`warning`) + low-priority `info` system notification
    let _ = ch
        .state
        .notifications
        .create_and_publish(craftoria::channels::CreateNotificationInput {
            category: "system".to_string(),
            severity: "info".to_string(),
            title: "Suppressed info in quiet mode".to_string(),
            body: "Should be skipped".to_string(),
            target_ref: None,
            correlation_id: "c_info".to_string(),
            session_id: None,
        })
        .await
        .unwrap();

    // Create a minimal task row so approval FK satisfies
    let (_mid, _) = setup_mock_model(&ch.state).await;
    let agent_id = create_default_agent(&ch.state, &_mid).await;
    let sess = ch
        .state
        .sessions
        .create(
            CreateSessionInput {
                agent_id: agent_id.clone(),
                workspace_id: None,
                title: Some("Notif Session".into()),
            },
            "corr_n",
        )
        .await
        .unwrap();
    let tid = format!("tsk_{}", craftoria::core::new_id());
    let tex_id = format!("tex_{}", craftoria::core::new_id());
    let tool_id: String = sqlx::query_scalar("SELECT id FROM tools LIMIT 1")
        .fetch_one(ch.state.db.read_pool())
        .await
        .unwrap();
    let mut tx = ch.state.db.begin_write().await.unwrap();
    sqlx::query("INSERT INTO tasks (id, session_id, agent_id, status, prompt_redacted, correlation_id) VALUES (?, ?, ?, 'RUNNING', 'run cmd', 'corr_n')")
        .bind(&tid)
        .bind(&sess.id)
        .bind(&agent_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tool_executions (id, task_id, agent_id, tool_id, args_redacted_json, status, correlation_id) VALUES (?, ?, ?, ?, '{\"command\":\"echo hi\"}', 'pending', 'corr_n')")
        .bind(&tex_id)
        .bind(&tid)
        .bind(&agent_id)
        .bind(&tool_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let (apr, _rx) = ch
        .state
        .approvals
        .create_tool_approval(CreateToolApprovalInput {
            task_id: &tid,
            agent_id: &agent_id,
            tool_execution_id: &tex_id,
            tool_name: "terminal.exec",
            risk_tier: RiskTier::High,
            args: &json!({"command": "echo hi"}),
            summary: "Run deployment script".to_string(),
            correlation_id: "corr_n",
        })
        .await
        .unwrap();

    let mut forwarded = false;
    for _ in 0..80 {
        let reqs = good_rec.requests.lock().unwrap().clone();
        if reqs.iter().any(|(_, p, _, b)| {
            p == "/sendMessage" && b["text"].as_str().unwrap_or("").contains("Approval")
        }) {
            forwarded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        forwarded,
        "expected approval notification forwarded despite sibling failing channel"
    );

    // Verify suppressed info notification was NOT persisted, while approval notification IS persisted
    let list_resp = client
        .get(format!("{base}/api/v1/notifications?unread_only=true"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let unread_hdr: i64 = list_resp
        .headers()
        .get("x-unread-count")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(unread_hdr, 1);
    let list_json: Value = list_resp.json().await.unwrap();
    let arr = list_json["data"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["category"], "approval");
    assert_eq!(arr[0]["target_ref"], apr.approval_id);

    // Mark read & verify unread_count drops to 0
    let nid = arr[0]["id"].as_str().unwrap().to_string();
    let mark = client
        .post(format!("{base}/api/v1/notifications/{nid}/read"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap();
    assert_eq!(mark.status(), StatusCode::OK);

    let after_read: Value = client
        .get(format!("{base}/api/v1/notifications?unread_only=true"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_read["data"].as_array().unwrap().len(), 0);

    // Emit session-bound `task.failed` event -> verify persistent `task` `error` notification created (`H8`)
    let fail_tid = format!("tsk_fail_{}", craftoria::core::new_id());
    ch.state.events.publish(EventEnvelope::new(
        "task.failed",
        "agent-runtime",
        craftoria::core::types::SourceDomain::Agent,
        fail_tid.clone(),
        "corr_fail",
        None,
        json!({ "task_id": fail_tid, "error": "Mock runtime failure" }),
    ));
    let mut saw_fail_notif = false;
    for _ in 0..30 {
        let list: Value = client
            .get(format!(
                "{base}/api/v1/notifications?category=task&severity=error"
            ))
            .bearer_auth(&ch.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if list["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["target_ref"].as_str() == Some(fail_tid.as_str()))
        {
            saw_fail_notif = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        saw_fail_notif,
        "expected persistent notification on task.failed"
    );
}

#[tokio::test]
async fn h9_multi_channel_shared_session_commands_and_dual_delivery() {
    let (mock_addr, mock_rec) = spawn_mock_channel_http_server(false).await;
    let ch = spawn_custom_harness(|cfg, _| {
        cfg.channels.allow_private_endpoints = true;
    })
    .await;
    let (model_id, mock_llm) = setup_mock_model(&ch.state).await;
    let agent_id = create_default_agent(&ch.state, &model_id).await;

    let client = Client::new();
    let base = format!("http://{}", ch.addr);

    // Create shared session from Web UI (`H2`)
    let sess: Value = client
        .post(format!("{base}/api/v1/sessions"))
        .bearer_auth(&ch.token)
        .json(&json!({ "agent_id": agent_id, "title": "Unified Session" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sess_id = sess["data"]["id"].as_str().unwrap().to_string();

    // Bind Telegram channel to the same shared session
    let tg: Value = client
        .post(format!("{base}/api/v1/channels"))
        .bearer_auth(&ch.token)
        .json(&json!({
            "channel_type": "telegram",
            "name": "Bridge TG",
            "external_chat_id": "4242",
            "session_id": sess_id,
            "default_agent_id": agent_id,
            "bot_token": "tg-bridge-tok",
            "webhook_secret": "tg-bridge-sec",
            "allowlist": ["4242"],
            "config": { "mode": "webhook", "api_base_url": format!("http://{mock_addr}") }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = tg["data"]["id"].as_str().unwrap().to_string();

    // Web UI submits turn #1
    mock_llm.push_turn(MockTurn::Text {
        deltas: vec!["Web turn done".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });
    let web_msg: Value = client
        .post(format!("{base}/api/v1/sessions/{sess_id}/messages"))
        .bearer_auth(&ch.token)
        .json(&json!({ "content": "From Web UI" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let web_tid = web_msg["data"]["task_id"].as_str().unwrap().to_string();
    common::wait_for_task_status(
        &ch.state,
        &web_tid,
        &[craftoria::core::types::TaskStatus::Completed],
    )
    .await;

    // Telegram `/status` and `/sessions` commands inspect shared session (`H9`)
    let _ = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "tg-bridge-sec")
        .json(&json!({
            "update_id": 200,
            "message": { "message_id": 1, "from": { "id": 4242 }, "chat": { "id": 4242 }, "text": "/status" }
        }))
        .send()
        .await
        .unwrap();
    let _ = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "tg-bridge-sec")
        .json(&json!({
            "update_id": 199,
            "message": { "message_id": 3, "from": { "id": 4242 }, "chat": { "id": 4242 }, "text": "/sessions" }
        }))
        .send()
        .await
        .unwrap();

    // Telegram regular message appends turn #2 into the EXACT SAME `A10` session while live WS is watching!
    let mut ws_req = format!("ws://{}/api/v1/ws", ch.addr)
        .into_client_request()
        .unwrap();
    ws_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", ch.token).parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
    ws.send(WsMsg::Text(
        json!({ "type": "subscribe", "topics": ["tasks", format!("session:{sess_id}")] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    mock_llm.push_turn(MockTurn::Text {
        deltas: vec!["Shared session reply".into()],
        usage: TokenUsage::default(),
        delay_per_delta: Duration::ZERO,
    });
    let hook_res: Value = client
        .post(format!("{base}/webhooks/channels/telegram/{chan_id}"))
        .header("X-Telegram-Bot-Api-Secret-Token", "tg-bridge-sec")
        .json(&json!({
            "update_id": 201,
            "message": { "message_id": 2, "from": { "id": 4242 }, "chat": { "id": 4242 }, "text": "Follow up from Telegram" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hook_tid = hook_res["data"]["task_ids"][0]
        .as_str()
        .unwrap()
        .to_string();
    common::wait_for_task_status(
        &ch.state,
        &hook_tid,
        &[craftoria::core::types::TaskStatus::Completed],
    )
    .await;

    // Verify chronological shared history contains both Web and Telegram turns (`A10` continuity)
    let msgs: Value = client
        .get(format!("{base}/api/v1/sessions/{sess_id}/messages"))
        .bearer_auth(&ch.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let contents: Vec<String> = msgs["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content_redacted"].as_str().unwrap().to_string())
        .collect();
    assert!(contents.iter().any(|c| c.contains("From Web UI")));
    assert!(contents.iter().any(|c| c.contains("Web turn done")));
    assert!(
        contents
            .iter()
            .any(|c| c.contains("Follow up from Telegram"))
    );
    assert!(contents.iter().any(|c| c.contains("Shared session reply")));

    // Verify BOTH Telegram received `/status` + task completion reply AND WS received completion frame
    let mut tg_saw_status = false;
    let mut tg_saw_sessions = false;
    let mut tg_saw_reply = false;
    for _ in 0..30 {
        for (_, p, _, b) in mock_rec.requests.lock().unwrap().iter() {
            if p == "/sendMessage" {
                let t = b["text"].as_str().unwrap_or("");
                if t.contains(&sess_id) && t.contains("COMPLETED") {
                    tg_saw_status = true;
                }
                if t.contains("Sessions:") && t.contains("Unified Session") {
                    tg_saw_sessions = true;
                }
                if t.contains("Shared session reply") {
                    tg_saw_reply = true;
                }
            }
        }
        if tg_saw_status && tg_saw_sessions && tg_saw_reply {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(tg_saw_status);
    assert!(tg_saw_sessions);
    assert!(tg_saw_reply);

    let mut ws_saw_completed = false;
    while let Ok(Some(Ok(WsMsg::Text(txt)))) =
        tokio::time::timeout(Duration::from_millis(250), ws.next()).await
    {
        let v: Value = serde_json::from_str(&txt).unwrap();
        if v["event"] == "task.completed" {
            ws_saw_completed = true;
            break;
        }
    }
    assert!(
        ws_saw_completed,
        "expected live WS task.completed on channel task"
    );
}

#[tokio::test]
async fn h1_static_web_ui_serving_and_0009_migration_check() {
    let ch = spawn_custom_harness(|cfg, tmp| {
        let web_dir = tmp.join("web_dist");
        std::fs::create_dir_all(web_dir.join("assets")).unwrap();
        std::fs::write(
            web_dir.join("index.html"),
            "<!doctype html><html><body>CRAFTORIA_INDEX</body></html>",
        )
        .unwrap();
        std::fs::write(web_dir.join("assets/app.js"), "console.log('ok');").unwrap();
        cfg.server.web_dir = Some(web_dir);
    })
    .await;

    let client = Client::new();
    let base = format!("http://{}", ch.addr);

    // 1. Root & SPA sub-routes return `index.html`
    let root = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(root.status(), StatusCode::OK);
    assert!(root.text().await.unwrap().contains("CRAFTORIA_INDEX"));

    let spa = client
        .get(format!("{base}/dashboard/chat"))
        .send()
        .await
        .unwrap();
    assert_eq!(spa.status(), StatusCode::OK);
    assert!(spa.text().await.unwrap().contains("CRAFTORIA_INDEX"));

    // 2. Static JS asset served with JS content-type
    let asset = client
        .get(format!("{base}/assets/app.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), StatusCode::OK);
    assert!(
        asset
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("javascript")
    );

    // 3. Unknown API route returns JSON `404` (`H3`), NEVER SPA HTML
    let api_404 = client
        .get(format!("{base}/api/v1/does-not-exist"))
        .send()
        .await
        .unwrap();
    assert_eq!(api_404.status(), StatusCode::NOT_FOUND);
    let err_json: Value = api_404.json().await.unwrap();
    assert_eq!(err_json["error"]["code"], "NOT_FOUND");

    // 4. Migration integrity check (`PRAGMA integrity_check` & `foreign_key_check`) + reopen persistence
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(ch.state.db.read_pool())
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(ch.state.db.read_pool())
        .await
        .unwrap();
    assert!(fk_rows.is_empty());

    // Confirm `0009` schema version applied and survives database reopen
    let mig_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM _sqlx_migrations WHERE version = 9 AND success = 1",
    )
    .fetch_one(ch.state.db.read_pool())
    .await
    .unwrap();
    assert_eq!(mig_count, 1);

    let cfg_reopen = common::test_config(ch.db_path.clone(), true);
    drop(ch.state);
    let reopened = AppState::initialize(cfg_reopen, CraftoriaPorts::default())
        .await
        .expect("reopen after 0009");
    let ok: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(reopened.db.read_pool())
        .await
        .unwrap();
    assert_eq!(ok, "ok");
}

#[tokio::test]
async fn h_migration_upgrade_v8_to_v9_preserves_data() {
    let temp_dir = TempDir::new().expect("tempdir");
    let db_path = temp_dir.path().join("upgrade_v8_v9.db");

    // Apply ONLY v1..v8 migrations first to simulate an existing Category G installation.
    let opts = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&db_path)
        .create_if_missing(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .expect("open v8 pool");

    sqlx::raw_sql(
        r#"
        CREATE TABLE IF NOT EXISTS _sqlx_migrations (
            version BIGINT PRIMARY KEY,
            description TEXT NOT NULL,
            installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            success BOOLEAN NOT NULL,
            checksum BLOB NOT NULL,
            execution_time BIGINT NOT NULL
        );
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let migrator = sqlx::migrate!("../../migrations");
    for m in migrator.iter().filter(|m| m.version <= 8) {
        sqlx::raw_sql(m.sql.as_ref()).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (?, ?, 1, ?, 1)",
        )
        .bind(m.version)
        .bind(m.description.as_ref())
        .bind(m.checksum.as_ref())
        .execute(&pool)
        .await
        .unwrap();
    }

    // Seed pre-v9 data (user, device, session, channel connection, notification)
    sqlx::query("INSERT INTO users (id, username, password_hash) VALUES ('usr_pre', 'legacy_owner', 'hash_pw')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO devices (id, user_id, name, device_type, token_hash) VALUES ('dev_pre', 'usr_pre', 'Legacy CLI', 'cli', 'legacy_tok_hash')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO channel_connections (id, channel_type, external_chat_id, allowlist_json, enabled) VALUES ('chn_pre', 'telegram', '777', '[\"777\"]', 1)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO notifications (id, category, severity, title, body) VALUES ('ntf_pre', 'system', 'info', 'Pre-upgrade note', 'Still present')")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    // Now initialize full AppState -> runs migration 0009 on top of v8 data
    let cfg = common::test_config(db_path, true);
    let state = AppState::initialize(cfg, CraftoriaPorts::default())
        .await
        .expect("upgrade v8->v9 init");

    let user_cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id = 'usr_pre'")
        .fetch_one(state.db.read_pool())
        .await
        .unwrap();
    assert_eq!(user_cnt, 1);

    let dev_scopes: String =
        sqlx::query_scalar("SELECT scopes_json FROM devices WHERE id = 'dev_pre'")
            .fetch_one(state.db.read_pool())
            .await
            .unwrap();
    assert_eq!(dev_scopes, "[\"*\"]");

    let chans = state.channels.list_channels().await.unwrap();
    assert!(
        chans
            .iter()
            .any(|c| c.id == "chn_pre" && c.allowlist == vec!["777".to_string()])
    );

    let (notifs, _, _) = state
        .notifications
        .list_notifications(false, None, None, None, 20)
        .await
        .unwrap();
    assert!(notifs.iter().any(|n| n.id == "ntf_pre"));

    let fk_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(state.db.read_pool())
        .await
        .unwrap();
    assert!(fk_rows.is_empty());

    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(state.db.read_pool())
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
}
