use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;

use crate::AppState;
use crate::agent::runtime::SteerAction;
use crate::api::extractors::{api_err, extract_token_from_headers};
use crate::core::error::CraftoriaError;
use crate::core::ids::{new_id, now_utc_iso};
use crate::events::{EventEnvelope, StreamFrame};
use crate::security::auth::AuthPrincipal;

#[derive(Deserialize)]
pub struct WsQuery {
    pub token: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WsClientMessage {
    Auth {
        token: String,
    },
    Subscribe {
        topics: Vec<String>,
    },
    Unsubscribe {
        topics: Vec<String>,
    },
    Ping,
    Command {
        event: String,
        #[serde(default)]
        payload: serde_json::Value,
    },
    Ack {
        #[allow(dead_code)]
        sequence: u64,
    },
}

/// `GET /api/v1/ws` — Real-time WebSocket hub (`H4`, `A8`).
///
/// Rejects `?token=` query tokens, validates `Origin`, supports header/cookie/auth-frame
/// authentication, and closes revoked sessions with code `4401`.
pub async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    // Prohibition (`SECURITY-ARCHITECTURE` Section 10.3): never allow tokens in URL query strings.
    if query.token.is_some() {
        return api_err(
            &state,
            CraftoriaError::Unauthorized(
                "authentication tokens in WebSocket URL query string are prohibited".into(),
            ),
            "ws_upgrade",
        );
    }

    // Validate Origin header if supplied (`CSWSH` defense).
    if let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok())
        && !state.config.server.allowed_origins.is_empty()
        && !state
            .config
            .server
            .allowed_origins
            .iter()
            .any(|allowed| allowed == origin)
    {
        return (StatusCode::FORBIDDEN, "Origin not allowed").into_response();
    }

    let initial_token = extract_token_from_headers(&headers).or_else(|| {
        headers
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .and_then(|protos| {
                protos
                    .split(',')
                    .map(str::trim)
                    .find_map(|p| p.strip_prefix("bearer."))
                    .map(str::to_string)
            })
    });

    let initial_principal = if let Some(tok) = initial_token {
        match state.auth.verify_bearer_token(&tok).await {
            Ok(p) => Some((p, tok)),
            Err(_) => {
                return api_err(
                    &state,
                    CraftoriaError::Unauthorized("invalid WebSocket token".into()),
                    "ws_upgrade",
                );
            }
        }
    } else if !state.config.server.require_auth {
        Some((
            AuthPrincipal {
                user_id: "local_owner".to_string(),
                device_id: None,
                auth_session_id: None,
                scopes: vec!["*".to_string()],
            },
            String::new(),
        ))
    } else {
        None
    };

    ws.on_upgrade(move |socket| handle_ws_socket(state, socket, initial_principal))
}

async fn handle_ws_socket(
    state: Arc<AppState>,
    socket: WebSocket,
    initial_auth: Option<(AuthPrincipal, String)>,
) {
    let (mut sender, mut receiver) = socket.split();
    let seq = AtomicU64::new(1);

    let mut principal_and_token = initial_auth;
    if principal_and_token.is_none() {
        // Expect initial `auth` frame within 10s if header/cookie wasn't supplied.
        let auth_wait = tokio::time::timeout(Duration::from_secs(10), receiver.next()).await;
        if let Ok(Some(Ok(Message::Text(txt)))) = auth_wait
            && let Ok(WsClientMessage::Auth { token }) = serde_json::from_str(&txt)
            && let Ok(p) = state.auth.verify_bearer_token(&token).await
        {
            principal_and_token = Some((p, token));
        }
    }

    let Some((_principal, active_token)) = principal_and_token else {
        let _ = sender
            .send(Message::Close(Some(CloseFrame {
                code: 4401,
                reason: "unauthorized".into(),
            })))
            .await;
        return;
    };

    let mut domain_rx = state.events.subscribe();
    let mut stream_rx = state.events.subscribe_stream();
    let mut subscribed_topics: HashSet<String> = HashSet::new();
    let mut auth_check_interval = tokio::time::interval(Duration::from_secs(5));
    auth_check_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = auth_check_interval.tick(), if state.config.server.require_auth && !active_token.is_empty() => {
                if state.auth.verify_bearer_token(&active_token).await.is_err() {
                    let warn_frame = ws_envelope(
                        "system.connection_warning",
                        "ws",
                        seq.fetch_add(1, Ordering::Relaxed),
                        serde_json::json!({ "reason": "session_revoked_or_expired" }),
                    );
                    let _ = sender.send(Message::Text(warn_frame.into())).await;
                    let _ = sender.send(Message::Close(Some(CloseFrame {
                        code: 4401,
                        reason: "session revoked or expired".into(),
                    }))).await;
                    break;
                }
            }
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(cmd) = serde_json::from_str::<WsClientMessage>(&text) else {
                            continue;
                        };
                        match cmd {
                            WsClientMessage::Ping => {
                                let pong = ws_envelope(
                                    "pong",
                                    "ws",
                                    seq.fetch_add(1, Ordering::Relaxed),
                                    serde_json::json!({}),
                                );
                                if sender.send(Message::Text(pong.into())).await.is_err() {
                                    break;
                                }
                            }
                            WsClientMessage::Subscribe { topics } => {
                                for t in topics {
                                    subscribed_topics.insert(t);
                                }
                            }
                            WsClientMessage::Unsubscribe { topics } => {
                                for t in topics {
                                    subscribed_topics.remove(&t);
                                }
                            }
                            WsClientMessage::Command { event, payload } => {
                                handle_ws_command(&state, &event, payload).await;
                            }
                            WsClientMessage::Ack { .. } | WsClientMessage::Auth { .. } => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
            ev = domain_rx.recv() => {
                match ev {
                    Ok(envelope) => {
                        if domain_event_matches_topics(&envelope, &subscribed_topics) {
                            let frame = ws_envelope(
                                &envelope.event_type,
                                &envelope.correlation_id,
                                seq.fetch_add(1, Ordering::Relaxed),
                                envelope.payload,
                            );
                            if sender.send(Message::Text(frame.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            s_ev = stream_rx.recv() => {
                match s_ev {
                    Ok(sf) => {
                        if stream_frame_matches_topics(&sf, &subscribed_topics) {
                            let payload = serde_json::to_value(&sf)
                                .ok()
                                .and_then(|mut v| v.as_object_mut().and_then(|m| m.remove("payload")))
                                .unwrap_or_default();
                            let frame = ws_envelope(
                                sf.event_name(),
                                sf.correlation_id(),
                                seq.fetch_add(1, Ordering::Relaxed),
                                payload,
                            );
                            if sender.send(Message::Text(frame.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn handle_ws_command(state: &AppState, event: &str, payload: serde_json::Value) {
    let corr_id = format!("cor_{}", new_id());
    match event {
        "task.cancel" => {
            if let Some(task_id) = payload.get("task_id").and_then(|v| v.as_str()) {
                let _ = state.runtime.cancel_task(task_id, &corr_id).await;
            }
        }
        "session.steer" => {
            if let Some(session_id) = payload.get("session_id").and_then(|v| v.as_str())
                && let Some(action_val) = payload.get("action").cloned()
                && let Ok(action) = serde_json::from_value::<SteerAction>(action_val)
            {
                let content = payload
                    .get("content")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let _ = state
                    .runtime
                    .steer_session(session_id, action, content, &corr_id)
                    .await;
            }
        }
        _ => {}
    }
}

fn domain_event_matches_topics(ev: &EventEnvelope, topics: &HashSet<String>) -> bool {
    if topics.is_empty() || topics.contains("*") {
        return true;
    }
    if (ev.event_type.starts_with("task.")
        || ev.event_type.starts_with("tool.")
        || ev.event_type.starts_with("agent.")
        || ev.event_type.starts_with("subagent.")
        || ev.event_type.starts_with("job.")
        || ev.event_type.starts_with("scheduler.")
        || ev.event_type.starts_with("heartbeat."))
        && (topics.contains("tasks") || topics.contains("automation"))
    {
        return true;
    }
    if ev.event_type.starts_with("subagent.") && topics.contains("subagents") {
        return true;
    }
    if ev.event_type.starts_with("agent.") && topics.contains("agents") {
        return true;
    }
    if (ev.event_type.starts_with("approval.") || ev.event_type.starts_with("notification."))
        && (topics.contains("notifications") || topics.contains("tasks"))
    {
        return true;
    }
    if ev.event_type.starts_with("system.") && topics.contains("system") {
        return true;
    }
    if let Some(sid) = ev.payload.get("session_id").and_then(|v| v.as_str())
        && topics.contains(&format!("session:{sid}"))
    {
        return true;
    }
    false
}

fn stream_frame_matches_topics(sf: &StreamFrame, topics: &HashSet<String>) -> bool {
    if topics.is_empty() || topics.contains("*") || topics.contains("tasks") {
        return true;
    }
    if let Some(sid) = sf.session_id()
        && topics.contains(&format!("session:{sid}"))
    {
        return true;
    }
    false
}

fn ws_envelope(
    event: &str,
    correlation_id: &str,
    sequence: u64,
    payload: serde_json::Value,
) -> String {
    serde_json::json!({
        "id": format!("ws_{}", new_id()),
        "protocol_version": 1,
        "type": if event == "pong" { "pong" } else { "event" },
        "event": event,
        "timestamp": now_utc_iso(),
        "correlation_id": correlation_id,
        "sequence": sequence,
        "payload": payload,
    })
    .to_string()
}
