use std::convert::Infallible;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use crate::AppState;
use crate::api::extractors::{AuthUser, RequestContext, api_err, require_scope};
use crate::core::error::CraftoriaError;
use crate::core::ids::new_id;
use crate::core::types::MessageRole;
use crate::providers::{NormalizedChatRequest, ProviderMessage, RequiredCapabilities, StreamChunk};

#[derive(Deserialize)]
pub struct OpenAiChatMessage {
    pub role: String,
    pub content: String,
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

/// `GET /v1/models` — OpenAI-compatible model listing (`L3`).
pub async fn list_openai_models(
    State(state): State<Arc<AppState>>,
    AuthUser(user): AuthUser,
    ctx: RequestContext,
) -> Response {
    if let Err(resp) = require_scope(&state, &user, "openai_api:use", "v1/models", &ctx).await {
        return resp;
    }
    match state.providers_registry.list_models(None, None, None).await {
        Ok(models) => {
            let data: Vec<serde_json::Value> = models
                .into_iter()
                .filter(|m| m.enabled)
                .map(|m| {
                    serde_json::json!({
                        "id": m.id,
                        "object": "model",
                        "owned_by": "craftoria",
                        "name": m.model_name,
                    })
                })
                .collect();
            Json(serde_json::json!({
                "object": "list",
                "data": data,
            }))
            .into_response()
        }
        Err(e) => api_err(&state, e, &ctx.request_id),
    }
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

    let messages: Vec<ProviderMessage> = body
        .messages
        .into_iter()
        .map(|m| ProviderMessage {
            role: MessageRole::from_db(&m.role).unwrap_or(MessageRole::User),
            content: state.redactor.redact_str(&m.content),
            tool_call_id: None,
            tool_calls: Vec::new(),
            attachments: Vec::new(),
        })
        .collect();

    let explicit_model = if body.model.trim().is_empty() {
        None
    } else {
        Some(body.model.clone())
    };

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
        ..Default::default()
    };

    if !body.stream {
        match state
            .fallback_executor
            .execute_with_fallback(
                None,
                None,
                None,
                None,
                &ctx.correlation_id,
                explicit_model.as_deref(),
                None,
                None,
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
            Err(e) => api_err(&state, e, &ctx.request_id),
        }
    } else {
        let (chunk_tx, chunk_rx) = tokio::sync::mpsc::channel::<StreamChunk>(64);
        let state_clone = state.clone();
        let corr_id = ctx.correlation_id.clone();
        let model_label = body.model.clone();
        let cmpl_id = format!("chatcmpl_{}", new_id());

        tokio::spawn(async move {
            let _ = state_clone
                .fallback_executor
                .execute_with_fallback(
                    None,
                    None,
                    None,
                    None,
                    &corr_id,
                    explicit_model.as_deref(),
                    None,
                    None,
                    &caps,
                    req,
                    Some(chunk_tx),
                )
                .await;
        });

        let stream = ReceiverStream::new(chunk_rx).filter_map(move |chunk| {
            let cid = cmpl_id.clone();
            let model_name = model_label.clone();
            let redactor = state.redactor.clone();
            match chunk {
                StreamChunk::TextDelta(delta) => {
                    let payload = serde_json::json!({
                        "id": cid,
                        "object": "chat.completion.chunk",
                        "model": model_name,
                        "choices": [{
                            "index": 0,
                            "delta": { "content": redactor.redact_str(&delta) },
                            "finish_reason": null
                        }]
                    });
                    Some(Ok::<Event, Infallible>(
                        Event::default().data(payload.to_string()),
                    ))
                }
                StreamChunk::Done { finish_reason } => {
                    let payload = serde_json::json!({
                        "id": cid,
                        "object": "chat.completion.chunk",
                        "model": model_name,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": finish_reason
                        }]
                    });
                    Some(Ok::<Event, Infallible>(
                        Event::default().data(payload.to_string()),
                    ))
                }
                _ => None,
            }
        });

        Sse::new(stream)
            .keep_alive(KeepAlive::default())
            .into_response()
    }
}
