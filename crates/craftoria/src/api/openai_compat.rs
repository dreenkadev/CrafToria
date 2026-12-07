use std::convert::Infallible;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use tokio_stream::wrappers::ReceiverStream;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::new_id;
use crate::core::types::MessageRole;
use crate::observability::BudgetCheckOutcome;
use crate::providers::{NormalizedChatRequest, ProviderMessage, RequiredCapabilities, StreamChunk};

#[derive(Deserialize)]
#[serde(untagged)]
pub enum OpenAiMessageContent {
    Text(String),
    Parts(Vec<OpenAiContentPart>),
}

#[derive(Deserialize)]
pub struct OpenAiContentPart {
    #[serde(rename = "type")]
    pub kind: String,
    pub text: Option<String>,
    pub image_url: Option<OpenAiImageUrlPart>,
}

#[derive(Deserialize)]
pub struct OpenAiImageUrlPart {
    pub url: String,
}

#[derive(Deserialize)]
pub struct OpenAiChatMessage {
    pub role: String,
    pub content: OpenAiMessageContent,
}

#[derive(Deserialize)]
pub struct OpenAiChatCompletionReq {
    pub model: String,
    pub messages: Vec<OpenAiChatMessage>,
    #[serde(default)]
    pub stream: bool,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

/// `GET /v1/models` — OpenAI-compatible model & agent listing (`L3`, `API-CONTRACT` Section 8).
pub async fn list_openai_models(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "openai_api:use", "v1/models", &ctx).await {
        return resp;
    }
    let models = match state.providers_registry.list_models(None, None, None).await {
        Ok(m) => m,
        Err(e) => return api_err(&state, e, &ctx.request_id),
    };
    let agents = state
        .agents
        .list_agents(Some(true))
        .await
        .unwrap_or_default();

    let mut data: Vec<serde_json::Value> = models
        .into_iter()
        .filter(|m| m.enabled)
        .map(|m| {
            serde_json::json!({
                "id": m.id,
                "object": "model",
                "owned_by": "craftoria",
                "name": m.model_name,
                "display_name": m.display_name,
                "capabilities": {
                    "streaming": m.supports_streaming,
                    "tools": m.supports_tools,
                    "vision": m.supports_vision,
                    "audio": m.supports_audio,
                    "image_generation": m.supports_image_generation,
                    "stt": m.supports_stt,
                    "tts": m.supports_tts,
                }
            })
        })
        .collect();

    for ag in agents {
        data.push(serde_json::json!({
            "id": ag.id,
            "object": "model",
            "owned_by": "craftoria-agent",
            "name": ag.name,
            "role_id": ag.role_id,
        }));
    }

    Json(serde_json::json!({
        "object": "list",
        "data": data,
    }))
    .into_response()
}

/// `POST /v1/chat/completions` — OpenAI-compatible completion & SSE streaming (`L3`, `A8`).
pub async fn chat_completions(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
    Json(body): Json<OpenAiChatCompletionReq>,
) -> Response {
    if let Err(resp) =
        require_scope(&state, &user, "openai_api:use", "v1/chat/completions", &ctx).await
    {
        return resp;
    }
    if body.messages.is_empty() {
        return api_err(
            &state,
            CraftoriaError::validation("EMPTY_MESSAGES", "messages array cannot be empty"),
            &ctx.request_id,
        );
    }

    let mut messages: Vec<ProviderMessage> = Vec::with_capacity(body.messages.len());
    let mut requires_vision = false;
    for m in body.messages {
        let role = MessageRole::from_db(&m.role).unwrap_or(MessageRole::User);
        match m.content {
            OpenAiMessageContent::Text(s) => {
                messages.push(ProviderMessage {
                    role,
                    content: state.redactor.redact_str(&s),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: Vec::new(),
                });
            }
            OpenAiMessageContent::Parts(parts) => {
                let mut text_parts = Vec::new();
                let mut atts = Vec::new();
                for p in parts {
                    match p.kind.as_str() {
                        "text" => {
                            if let Some(t) = p.text {
                                text_parts.push(state.redactor.redact_str(&t));
                            }
                        }
                        "image_url" => {
                            if let Some(iu) = p.image_url {
                                match state
                                    .multimodal
                                    .prepare_image(crate::multimodal::MediaSource::Inline {
                                        data_or_url: iu.url,
                                        mime_type: None,
                                        filename: None,
                                        duration_secs: None,
                                    })
                                    .await
                                {
                                    Ok(prep) => {
                                        requires_vision = true;
                                        atts.push(prep.attachment);
                                    }
                                    Err(e) => return api_err(&state, e, &ctx.request_id),
                                }
                            }
                        }
                        _ => {}
                    }
                }
                messages.push(ProviderMessage {
                    role,
                    content: text_parts.join("\n"),
                    tool_call_id: None,
                    tool_calls: Vec::new(),
                    attachments: atts,
                });
            }
        }
    }

    // Map OpenAI `model` field either to a Craftoria agent (`agent:<id>` / `ag_*` / agent name)
    // or a configured model identifier (`id`, `model_name`, or `provider/model`) (`L3`).
    let mut resolved_agent_id: Option<String> = None;
    let mut resolved_agent_ws: Option<String> = None;
    let mut agent_preferred_model: Option<String> = None;
    let mut role_default_model: Option<String> = None;

    let raw_target = body.model.trim();
    let agent_lookup = raw_target.strip_prefix("agent:").unwrap_or(raw_target);
    if !agent_lookup.is_empty()
        && let Ok(Some(ag)) = state.agents.get_agent(agent_lookup).await
        && ag.enabled
    {
        agent_preferred_model = ag.preferred_model_id.clone();
        resolved_agent_ws = ag.workspace_id.clone();
        if let Ok(Some(role)) = state.agents.get_role(&ag.role_id).await {
            role_default_model = role.default_model_id;
            if !messages.iter().any(|m| m.role == MessageRole::System)
                && !role.system_prompt.trim().is_empty()
            {
                messages.insert(
                    0,
                    ProviderMessage {
                        role: MessageRole::System,
                        content: role.system_prompt,
                        tool_call_id: None,
                        tool_calls: Vec::new(),
                        attachments: Vec::new(),
                    },
                );
            }
        }
        resolved_agent_id = Some(ag.id);
    }

    let explicit_model = if resolved_agent_id.is_some() || raw_target.is_empty() {
        None
    } else {
        match state
            .providers_registry
            .resolve_model_identifier(raw_target)
            .await
        {
            Ok(Some(mid)) => Some(mid),
            _ => Some(raw_target.to_string()),
        }
    };

    // Enforce `W42` Compute Budget upfront (`API-CONTRACT` Section 8, `L3` Section 13).
    match state
        .budget_checker
        .check(
            "",
            resolved_agent_id.as_deref().unwrap_or(""),
            resolved_agent_ws.as_deref(),
        )
        .await
    {
        Ok(BudgetCheckOutcome::Exceeded { reason, .. }) => {
            return openai_budget_exceeded_response(&reason, &ctx.request_id);
        }
        Err(e) => return api_err(&state, e, &ctx.request_id),
        Ok(BudgetCheckOutcome::WithinBudget) => {}
    }

    let req = NormalizedChatRequest {
        model_name: body.model.clone(),
        messages,
        tools: Vec::new(),
        temperature: body.temperature,
        max_tokens: body.max_tokens,
        stream: body.stream,
    };

    let caps = RequiredCapabilities {
        streaming: body.stream,
        vision: requires_vision,
        ..Default::default()
    };

    if !body.stream {
        match state
            .fallback_executor
            .execute_with_fallback(
                None,
                None,
                resolved_agent_id.as_deref(),
                resolved_agent_ws.as_deref(),
                &ctx.correlation_id,
                explicit_model.as_deref(),
                agent_preferred_model.as_deref(),
                role_default_model.as_deref(),
                &caps,
                req,
                None,
            )
            .await
        {
            Ok(res) => Json(serde_json::json!({
                "id": format!("chatcmpl_{}", new_id()),
                "object": "chat.completion",
                "model": res.model_name,
                "choices": [{
                    "index": 0,
                    "message": {
                        "role": "assistant",
                        "content": state.redactor.redact_str(&res.response.content),
                    },
                    "finish_reason": res.response.finish_reason,
                }],
                "usage": {
                    "prompt_tokens": res.response.usage.input_tokens,
                    "completion_tokens": res.response.usage.output_tokens,
                    "total_tokens": res.response.usage.input_tokens + res.response.usage.output_tokens,
                }
            }))
            .into_response(),
            Err(CraftoriaError::ProviderUnavailable {
                code: "COMPUTE_BUDGET_EXCEEDED_PAUSE" | "COMPUTE_BUDGET_EXCEEDED_FAIL",
                message,
                ..
            }) => openai_budget_exceeded_response(&message, &ctx.request_id),
            Err(e) => api_err(&state, e, &ctx.request_id),
        }
    } else {
        // Preflight route resolution so invalid/unavailable models return proper HTTP errors before SSE.
        if let Err(e) = state
            .provider_router
            .resolve_route(
                explicit_model.as_deref(),
                agent_preferred_model.as_deref(),
                role_default_model.as_deref(),
                &caps,
            )
            .await
        {
            return api_err(&state, e, &ctx.request_id);
        }

        let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<StreamChunk>(64);
        let (sse_tx, sse_rx) =
            tokio::sync::mpsc::channel::<std::result::Result<Event, Infallible>>(64);
        let state_clone = state.clone();
        let corr_id = ctx.correlation_id.clone();
        let model_label = body.model.clone();
        let cmpl_id = format!("chatcmpl_{}", new_id());
        let agent_id_owned = resolved_agent_id.clone();
        let ws_id_owned = resolved_agent_ws.clone();

        tokio::spawn(async move {
            let _ = state_clone
                .fallback_executor
                .execute_with_fallback(
                    None,
                    None,
                    agent_id_owned.as_deref(),
                    ws_id_owned.as_deref(),
                    &corr_id,
                    explicit_model.as_deref(),
                    agent_preferred_model.as_deref(),
                    role_default_model.as_deref(),
                    &caps,
                    req,
                    Some(chunk_tx),
                )
                .await;
        });

        let redactor = state.redactor.clone();
        tokio::spawn(async move {
            let mut stream_redactor =
                crate::security::redaction::StreamingSecretRedactor::new(redactor);
            let mut sent_done = false;
            while let Some(chunk) = chunk_rx.recv().await {
                match chunk {
                    StreamChunk::TextDelta(delta) => {
                        let safe = stream_redactor.push(&delta);
                        if safe.is_empty() {
                            continue;
                        }
                        let payload = serde_json::json!({
                            "id": cmpl_id,
                            "object": "chat.completion.chunk",
                            "model": model_label,
                            "choices": [{
                                "index": 0,
                                "delta": { "content": safe },
                                "finish_reason": null
                            }]
                        });
                        if sse_tx
                            .send(Ok(Event::default().data(payload.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    StreamChunk::Done { finish_reason } => {
                        let tail = stream_redactor.finish();
                        if !tail.is_empty() {
                            let tail_payload = serde_json::json!({
                                "id": cmpl_id,
                                "object": "chat.completion.chunk",
                                "model": model_label,
                                "choices": [{
                                    "index": 0,
                                    "delta": { "content": tail },
                                    "finish_reason": null
                                }]
                            });
                            if sse_tx
                                .send(Ok(Event::default().data(tail_payload.to_string())))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        sent_done = true;
                        let payload = serde_json::json!({
                            "id": cmpl_id,
                            "object": "chat.completion.chunk",
                            "model": model_label,
                            "choices": [{
                                "index": 0,
                                "delta": {},
                                "finish_reason": finish_reason
                            }]
                        });
                        if sse_tx
                            .send(Ok(Event::default().data(payload.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                        let _ = sse_tx.send(Ok(Event::default().data("[DONE]"))).await;
                    }
                    _ => {}
                }
            }
            if !sent_done {
                let _ = sse_tx.send(Ok(Event::default().data("[DONE]"))).await;
            }
        });

        Sse::new(ReceiverStream::new(sse_rx))
            .keep_alive(KeepAlive::default())
            .into_response()
    }
}

fn openai_budget_exceeded_response(message: &str, request_id: &str) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "error": {
                "code": "COMPUTE_BUDGET_EXCEEDED",
                "type": "insufficient_quota",
                "message": message,
                "retryable": false,
                "request_id": request_id,
            }
        })),
    )
        .into_response()
}
