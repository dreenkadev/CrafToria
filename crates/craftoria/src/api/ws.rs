use std::collections::{HashMap, HashSet};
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
use crate::security::audit::AuditEntry;
use crate::security::auth::{AuthPrincipal, AuthRevocationEvent};

const MAX_WS_INCOMING_BYTES: usize = 64 * 1024;
const WORLD_COALESCE_INTERVAL_MS: u64 = 50; // ~20 Hz cap (`FR-H4-002`, UI Spec §16)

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
/// Enforces CSWSH `Origin` validation, prohibits URL `?token=`, authenticates via
/// `HttpOnly` cookie / `Authorization` / `Sec-WebSocket-Protocol` / initial `auth` frame,
/// enforces per-topic & per-command `I9` authorization, throttles high-frequency `world.*`
/// updates to 20 Hz, and closes revoked sessions/devices immediately with code `4401`.
pub async fn ws_upgrade(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    // Prohibition (`SECURITY-ARCHITECTURE` §10.3): never allow tokens in URL query strings.
    if query.token.is_some() {
        state
            .auth
            .audit_auth_failure("/api/v1/ws", "query_token_prohibited", None)
            .await;
        return api_err(
            &state,
            CraftoriaError::Unauthorized(
                "authentication tokens in WebSocket URL query string are prohibited".into(),
            ),
            "ws_upgrade",
        );
    }

    // Strict Origin validation when Origin header is present (CSWSH defense).
    if let Some(origin_hdr) = headers.get("origin") {
        let Ok(origin) = origin_hdr.to_str() else {
            return (StatusCode::FORBIDDEN, "Invalid Origin").into_response();
        };
        if !is_origin_allowed(origin, &headers, &state.config.server.allowed_origins) {
            state
                .auth
                .audit_auth_failure("/api/v1/ws", "disallowed_origin", None)
                .await;
            return api_err(
                &state,
                CraftoriaError::forbidden("ORIGIN_NOT_ALLOWED", "WebSocket Origin not allowed"),
                "ws_upgrade",
            );
        }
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
                state
                    .auth
                    .audit_auth_failure("/api/v1/ws", "invalid_token", None)
                    .await;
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

    let ws = ws.max_message_size(MAX_WS_INCOMING_BYTES);
    ws.on_upgrade(move |socket| handle_ws_socket(state, socket, initial_principal))
}

async fn handle_ws_socket(
    state: Arc<AppState>,
    socket: WebSocket,
    initial_auth: Option<(AuthPrincipal, String)>,
) {
    let (mut sender, mut receiver) = socket.split();
    let seq = AtomicU64::new(1);
    let mut authenticated_via_frame = false;

    let mut principal_and_token = initial_auth;
    if principal_and_token.is_none() {
        // Expect initial `auth` frame within 10s if header/cookie wasn't supplied.
        let auth_wait = tokio::time::timeout(Duration::from_secs(10), receiver.next()).await;
        if let Ok(Some(Ok(Message::Text(txt)))) = auth_wait
            && txt.len() <= MAX_WS_INCOMING_BYTES
            && let Ok(WsClientMessage::Auth { token }) = serde_json::from_str(&txt)
            && let Ok(p) = state.auth.verify_bearer_token(&token).await
        {
            principal_and_token = Some((p, token));
            authenticated_via_frame = true;
        }
    }

    let Some((principal, active_token)) = principal_and_token else {
        state
            .auth
            .audit_auth_failure("/api/v1/ws", "missing_or_invalid_ws_auth", None)
            .await;
        let _ = sender
            .send(Message::Close(Some(CloseFrame {
                code: 4401,
                reason: "unauthorized".into(),
            })))
            .await;
        return;
    };

    // Track active authenticated WS clients (`K4`, `AC-K4-001`) with RAII Drop guard.
    let _ws_client_guard = state.monitor.track_ws_client();

    if authenticated_via_frame {
        let ack = ws_frame(
            "event",
            "auth.ok",
            "ws",
            seq.fetch_add(1, Ordering::Relaxed),
            serde_json::json!({
                "user_id": principal.user_id,
                "device_id": principal.device_id,
            }),
        );
        if sender.send(Message::Text(ack.into())).await.is_err() {
            return;
        }
    }

    let mut domain_rx = state.events.subscribe();
    let mut stream_rx = state.events.subscribe_stream();
    let mut revocations_rx = state.auth.subscribe_revocations();
    let mut subscribed_topics: HashSet<String> = HashSet::new();
    let mut auth_check_interval = tokio::time::interval(Duration::from_secs(15));
    auth_check_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut world_coalesce_tick =
        tokio::time::interval(Duration::from_millis(WORLD_COALESCE_INTERVAL_MS));
    world_coalesce_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pending_world_events: HashMap<String, EventEnvelope> = HashMap::new();

    loop {
        tokio::select! {
            rev = revocations_rx.recv(), if state.config.server.require_auth || !active_token.is_empty() || principal.device_id.is_some() => {
                if let Ok(ev) = rev {
                    let matched = match &ev {
                        AuthRevocationEvent::Device(dev_id) => {
                            principal.device_id.as_deref() == Some(dev_id.as_str())
                        }
                        AuthRevocationEvent::Session(sess_id) => {
                            principal.auth_session_id.as_deref() == Some(sess_id.as_str())
                        }
                    };
                    if matched {
                        close_revoked_ws(&mut sender, &seq).await;
                        break;
                    }
                }
            }
            _ = auth_check_interval.tick(), if !active_token.is_empty() => {
                if state.auth.verify_bearer_token(&active_token).await.is_err() {
                    close_revoked_ws(&mut sender, &seq).await;
                    break;
                }
            }
            _ = world_coalesce_tick.tick(), if !pending_world_events.is_empty() => {
                for (_, envelope) in pending_world_events.drain() {
                    let scrubbed_payload = state.redactor.redact_json(&envelope.payload);
                    let frame = ws_frame(
                        "event",
                        &envelope.event_type,
                        &envelope.correlation_id,
                        seq.fetch_add(1, Ordering::Relaxed),
                        scrubbed_payload,
                    );
                    if sender.send(Message::Text(frame.into())).await.is_err() {
                        return;
                    }
                }
            }
            incoming = receiver.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > MAX_WS_INCOMING_BYTES {
                            let err_frame = ws_frame(
                                "error",
                                "error",
                                "ws",
                                seq.fetch_add(1, Ordering::Relaxed),
                                serde_json::json!({
                                    "code": "PAYLOAD_TOO_LARGE",
                                    "message": "WebSocket message exceeds size limit",
                                }),
                            );
                            let _ = sender.send(Message::Text(err_frame.into())).await;
                            continue;
                        }
                        let Ok(cmd) = serde_json::from_str::<WsClientMessage>(&text) else {
                            let err_frame = ws_frame(
                                "error",
                                "error",
                                "ws",
                                seq.fetch_add(1, Ordering::Relaxed),
                                serde_json::json!({
                                    "code": "INVALID_WS_MESSAGE",
                                    "message": "malformed WebSocket client message",
                                }),
                            );
                            if sender.send(Message::Text(err_frame.into())).await.is_err() {
                                break;
                            }
                            continue;
                        };
                        match cmd {
                            WsClientMessage::Ping => {
                                let pong = ws_frame(
                                    "pong",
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
                                    let trimmed = t.trim().to_string();
                                    if trimmed.is_empty() {
                                        continue;
                                    }
                                    if can_subscribe_topic(&principal, &trimmed) {
                                        subscribed_topics.insert(trimmed);
                                    } else {
                                        record_ws_scope_denial(&state, &principal, &format!("topic:{trimmed}")).await;
                                        let err_frame = ws_frame(
                                            "error",
                                            "error",
                                            "ws",
                                            seq.fetch_add(1, Ordering::Relaxed),
                                            serde_json::json!({
                                                "code": "INSUFFICIENT_SCOPE",
                                                "message": format!("not authorized to subscribe to topic '{trimmed}'"),
                                            }),
                                        );
                                        if sender.send(Message::Text(err_frame.into())).await.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                            WsClientMessage::Unsubscribe { topics } => {
                                for t in topics {
                                    subscribed_topics.remove(t.trim());
                                }
                            }
                            WsClientMessage::Command { event, payload } => {
                                if let Some(err_payload) = handle_ws_command(&state, &principal, &event, payload).await {
                                    let err_frame = ws_frame(
                                        "error",
                                        "error",
                                        "ws",
                                        seq.fetch_add(1, Ordering::Relaxed),
                                        err_payload,
                                    );
                                    if sender.send(Message::Text(err_frame.into())).await.is_err() {
                                        break;
                                    }
                                }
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
                        if !domain_event_matches_topics(&envelope, &principal, &subscribed_topics) {
                            continue;
                        }
                        if envelope.event_type.starts_with("world.") || envelope.event_type.starts_with("progression.") {
                            // Coalesce high-frequency world updates (`FR-H4-002`).
                            let key = format!("{}:{}", envelope.event_type, envelope.aggregate_id);
                            if pending_world_events.len() < 256 {
                                pending_world_events.insert(key, envelope);
                            }
                            continue;
                        }
                        let scrubbed_payload = state.redactor.redact_json(&envelope.payload);
                        let frame = ws_frame(
                            "event",
                            &envelope.event_type,
                            &envelope.correlation_id,
                            seq.fetch_add(1, Ordering::Relaxed),
                            scrubbed_payload,
                        );
                        if sender.send(Message::Text(frame.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            s_ev = stream_rx.recv() => {
                match s_ev {
                    Ok(sf) => {
                        if stream_frame_matches_topics(&sf, &principal, &subscribed_topics) {
                            let payload = serde_json::to_value(&sf)
                                .ok()
                                .and_then(|mut v| v.as_object_mut().and_then(|m| m.remove("payload")))
                                .unwrap_or_default();
                            let scrubbed_payload = state.redactor.redact_json(&payload);
                            let frame = ws_frame(
                                "event",
                                sf.event_name(),
                                sf.correlation_id(),
                                seq.fetch_add(1, Ordering::Relaxed),
                                scrubbed_payload,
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

async fn close_revoked_ws(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    seq: &AtomicU64,
) {
    let warn_frame = ws_frame(
        "event",
        "system.connection_warning",
        "ws",
        seq.fetch_add(1, Ordering::Relaxed),
        serde_json::json!({ "reason": "session_revoked_or_expired" }),
    );
    let _ = sender.send(Message::Text(warn_frame.into())).await;
    let _ = sender
        .send(Message::Close(Some(CloseFrame {
            code: 4401,
            reason: "session revoked or expired".into(),
        })))
        .await;
}

async fn record_ws_scope_denial(state: &AppState, principal: &AuthPrincipal, target: &str) {
    let _ = state
        .audit
        .record(AuditEntry {
            actor_type: "device".to_string(),
            actor_id: principal
                .device_id
                .clone()
                .or_else(|| Some(principal.user_id.clone())),
            action: "ws.scope_denied".to_string(),
            target_resource: target.to_string(),
            outcome: "deny".to_string(),
            metadata: serde_json::json!({ "user_id": principal.user_id }),
            correlation_id: None,
        })
        .await;
}

fn can_subscribe_topic(principal: &AuthPrincipal, topic: &str) -> bool {
    if principal.has_scope("*") {
        return true;
    }
    match topic {
        "*" => false,
        "tasks" | "subagents" => principal.has_scope("tasks:read"),
        "automation" => principal.has_scope("automation:read"),
        "agents" => principal.has_scope("agents:read") || principal.has_scope("tasks:read"),
        "workspaces" => principal.has_scope("workspaces:read"),
        "artifacts" => principal.has_scope("artifacts:read"),
        "notifications" => principal.has_scope("notifications:read"),
        "system" => principal.has_scope("system:read"),
        "observability" => {
            principal.has_scope("observability:read") || principal.has_scope("system:read")
        }
        "world" => principal.has_scope("world:read") || principal.has_scope("system:read"),
        t if t.starts_with("session:") => principal.has_scope("sessions:read"),
        _ => false,
    }
}

async fn handle_ws_command(
    state: &AppState,
    principal: &AuthPrincipal,
    event: &str,
    payload: serde_json::Value,
) -> Option<serde_json::Value> {
    let corr_id = format!("cor_{}", new_id());
    match event {
        "task.cancel" => {
            if !principal.has_scope("tasks:write") {
                record_ws_scope_denial(state, principal, "command:task.cancel").await;
                return Some(serde_json::json!({
                    "code": "INSUFFICIENT_SCOPE",
                    "message": "caller lacks required scope 'tasks:write'",
                }));
            }
            if let Some(task_id) = payload.get("task_id").and_then(|v| v.as_str()) {
                let _ = state.runtime.cancel_task(task_id, &corr_id).await;
            }
            None
        }
        "session.steer" => {
            if !principal.has_scope("sessions:write") {
                record_ws_scope_denial(state, principal, "command:session.steer").await;
                return Some(serde_json::json!({
                    "code": "INSUFFICIENT_SCOPE",
                    "message": "caller lacks required scope 'sessions:write'",
                }));
            }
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
            None
        }
        other => Some(serde_json::json!({
            "code": "UNKNOWN_WS_COMMAND",
            "message": format!("unsupported WebSocket command '{other}'"),
        })),
    }
}

fn domain_event_matches_topics(
    ev: &EventEnvelope,
    principal: &AuthPrincipal,
    topics: &HashSet<String>,
) -> bool {
    if topics.is_empty() {
        return principal.has_scope("*");
    }
    if topics.contains("*") {
        return principal.has_scope("*");
    }
    if (ev.event_type.starts_with("task.")
        || ev.event_type.starts_with("tool.")
        || ev.event_type.starts_with("agent.")
        || ev.event_type.starts_with("subagent."))
        && topics.contains("tasks")
        && principal.has_scope("tasks:read")
    {
        return true;
    }
    if (ev.event_type.starts_with("job.")
        || ev.event_type.starts_with("scheduler.")
        || ev.event_type.starts_with("heartbeat."))
        && (topics.contains("automation") && principal.has_scope("automation:read")
            || topics.contains("tasks") && principal.has_scope("tasks:read"))
    {
        return true;
    }
    if ev.event_type.starts_with("subagent.")
        && topics.contains("subagents")
        && principal.has_scope("tasks:read")
    {
        return true;
    }
    if ev.event_type.starts_with("agent.")
        && topics.contains("agents")
        && (principal.has_scope("agents:read") || principal.has_scope("tasks:read"))
    {
        return true;
    }
    if ev.event_type.starts_with("approval.")
        && (topics.contains("notifications") || topics.contains("tasks"))
        && (principal.has_scope("approvals:read") || principal.has_scope("notifications:read"))
    {
        return true;
    }
    if (ev.event_type.starts_with("notification.")
        || ev.event_type == "system.notification_created")
        && (topics.contains("notifications") || topics.contains("tasks"))
        && principal.has_scope("notifications:read")
    {
        return true;
    }
    if ev.event_type.starts_with("workspace.")
        && (topics.contains("workspaces") || topics.contains("tasks"))
        && principal.has_scope("workspaces:read")
    {
        return true;
    }
    if ev.event_type.starts_with("artifact.")
        && (topics.contains("artifacts")
            || topics.contains("workspaces")
            || topics.contains("tasks"))
        && (principal.has_scope("artifacts:read") || principal.has_scope("workspaces:read"))
    {
        return true;
    }
    if (ev.event_type.starts_with("system.") || ev.event_type.starts_with("security."))
        && topics.contains("system")
        && principal.has_scope("system:read")
    {
        return true;
    }
    if (ev.event_type.starts_with("system.")
        || ev.event_type.starts_with("error.")
        || ev.event_type.starts_with("usage.")
        || ev.event_type.starts_with("task.")
        || ev.event_type.starts_with("tool."))
        && topics.contains("observability")
        && (principal.has_scope("observability:read") || principal.has_scope("system:read"))
    {
        return true;
    }
    if (ev.event_type.starts_with("world.") || ev.event_type.starts_with("progression."))
        && topics.contains("world")
        && (principal.has_scope("world:read") || principal.has_scope("system:read"))
    {
        return true;
    }
    if let Some(sid) = ev.payload.get("session_id").and_then(|v| v.as_str())
        && topics.contains(&format!("session:{sid}"))
        && principal.has_scope("sessions:read")
    {
        return true;
    }
    false
}

fn stream_frame_matches_topics(
    sf: &StreamFrame,
    principal: &AuthPrincipal,
    topics: &HashSet<String>,
) -> bool {
    if topics.is_empty() || topics.contains("*") {
        return principal.has_scope("*");
    }
    if topics.contains("tasks")
        && (principal.has_scope("tasks:read") && principal.has_scope("sessions:read"))
    {
        return true;
    }
    if let Some(sid) = sf.session_id()
        && topics.contains(&format!("session:{sid}"))
        && principal.has_scope("sessions:read")
    {
        return true;
    }
    false
}

fn is_origin_allowed(origin: &str, headers: &HeaderMap, allowed_origins: &[String]) -> bool {
    let trimmed = origin.trim();
    if allowed_origins
        .iter()
        .any(|a| a.eq_ignore_ascii_case(trimmed))
    {
        return true;
    }
    let Some(host_hdr) = headers.get("host").and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    let Some(origin_host) = parsed.host_str() else {
        return false;
    };
    let authority = match parsed.port() {
        Some(p) => format!("{origin_host}:{p}"),
        None => origin_host.to_string(),
    };
    authority.eq_ignore_ascii_case(host_hdr.trim())
}

fn ws_frame(
    msg_type: &str,
    event: &str,
    correlation_id: &str,
    sequence: u64,
    payload: serde_json::Value,
) -> String {
    serde_json::json!({
        "id": format!("ws_{}", new_id()),
        "protocol_version": 1,
        "type": msg_type,
        "event": event,
        "timestamp": now_utc_iso(),
        "correlation_id": correlation_id,
        "sequence": sequence,
        "payload": payload,
    })
    .to_string()
}
