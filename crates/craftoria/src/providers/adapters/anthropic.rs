use std::collections::BTreeMap;
use std::time::Instant;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::core::types::{MessageRole, ProviderType};
use crate::providers::adapters::openai::{map_http_error, map_reqwest_error};
use crate::providers::adapters::{
    AdapterCallContext, AdapterCapabilities, ProviderAdapter, verify_outbound_target,
};
use crate::providers::types::{
    NormalizedChatRequest, NormalizedChatResponse, ProviderError, StreamChunk, TokenUsage,
    ToolCallRequest,
};

pub struct AnthropicAdapter {
    _client: reqwest::Client,
}

impl AnthropicAdapter {
    pub fn new(client: reqwest::Client) -> Self {
        Self { _client: client }
    }

    fn build_body(&self, req: &NormalizedChatRequest) -> serde_json::Value {
        let mut system_parts = Vec::new();
        let mut messages = Vec::new();

        for m in &req.messages {
            match m.role {
                MessageRole::System => system_parts.push(m.content.clone()),
                MessageRole::User => {
                    if m.attachments.iter().any(|a| a.attachment_type == "image") {
                        let mut blocks = Vec::new();
                        for att in &m.attachments {
                            if att.attachment_type != "image" {
                                continue;
                            }
                            if let Some((media_type, b64)) =
                                split_image_data_uri(&att.data_or_url, att.mime_type.as_deref())
                            {
                                blocks.push(serde_json::json!({
                                    "type": "image",
                                    "source": {
                                        "type": "base64",
                                        "media_type": media_type,
                                        "data": b64,
                                    }
                                }));
                            } else if att.data_or_url.starts_with("http://")
                                || att.data_or_url.starts_with("https://")
                            {
                                blocks.push(serde_json::json!({
                                    "type": "image",
                                    "source": {
                                        "type": "url",
                                        "url": att.data_or_url,
                                    }
                                }));
                            }
                        }
                        if !m.content.is_empty() || blocks.is_empty() {
                            blocks.push(serde_json::json!({ "type": "text", "text": m.content }));
                        }
                        messages.push(serde_json::json!({
                            "role": "user",
                            "content": blocks,
                        }));
                    } else {
                        messages.push(serde_json::json!({
                            "role": "user",
                            "content": m.content
                        }));
                    }
                }
                MessageRole::Tool => {
                    let result_block = serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                        "content": m.content
                    });
                    // Coalesce consecutive tool results into a single `user` message as required by Anthropic Messages API (`F-20`).
                    if let Some(last) = messages.last_mut()
                        && last.get("role").and_then(|v| v.as_str()) == Some("user")
                        && let Some(arr) = last.get_mut("content").and_then(|v| v.as_array_mut())
                        && arr
                            .first()
                            .and_then(|b| b.get("type"))
                            .and_then(|v| v.as_str())
                            == Some("tool_result")
                    {
                        arr.push(result_block);
                    } else {
                        messages.push(serde_json::json!({
                            "role": "user",
                            "content": [result_block]
                        }));
                    }
                }
                MessageRole::Assistant => {
                    if m.tool_calls.is_empty() {
                        messages.push(serde_json::json!({
                            "role": "assistant",
                            "content": m.content
                        }));
                    } else {
                        let mut blocks = Vec::new();
                        if !m.content.is_empty() {
                            blocks.push(serde_json::json!({ "type": "text", "text": m.content }));
                        }
                        for tc in &m.tool_calls {
                            blocks.push(serde_json::json!({
                                "type": "tool_use",
                                "id": tc.id,
                                "name": tc.name,
                                "input": tc.arguments
                            }));
                        }
                        messages.push(serde_json::json!({
                            "role": "assistant",
                            "content": blocks
                        }));
                    }
                }
            }
        }

        let mut body = serde_json::json!({
            "model": req.model_name,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "stream": req.stream,
        });

        if !system_parts.is_empty() {
            body["system"] = serde_json::Value::String(system_parts.join("\n\n"));
        }
        if !req.tools.is_empty() {
            let tools: Vec<serde_json::Value> = req
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters_schema
                    })
                })
                .collect();
            body["tools"] = serde_json::Value::Array(tools);
        }
        if let Some(temp) = req.temperature {
            body["temperature"] = serde_json::json!(temp);
        }

        body
    }
}

#[async_trait]
impl ProviderAdapter for AnthropicAdapter {
    fn provider_type(&self) -> ProviderType {
        ProviderType::Anthropic
    }

    fn declared_capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            streaming: true,
            tool_calling: true,
            vision: true,
            audio: false,
            image_gen: false,
            stt: false,
            tts: false,
        }
    }

    async fn chat_completion(
        &self,
        ctx: &AdapterCallContext,
        mut req: NormalizedChatRequest,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        req.stream = false;
        let base = ctx.base_url.trim_end_matches('/');
        let endpoint = format!("{base}/v1/messages");
        let client = verify_outbound_target(
            &endpoint,
            ProviderType::Anthropic,
            ctx.allow_private_endpoints,
        )
        .await?;

        let api_key = ctx
            .api_key
            .as_deref()
            .ok_or_else(|| ProviderError::AuthInvalid("Anthropic API key missing".into()))?;

        let resp = client
            .post(&endpoint)
            .timeout(ctx.timeout)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&self.build_body(&req))
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.map_err(map_reqwest_error)?;
        if !status.is_success() {
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        let parsed: AnthropicMessageResponse =
            serde_json::from_str(&text).map_err(|e| ProviderError::ServerError {
                status: 502,
                message: format!("malformed Anthropic response JSON: {e}"),
            })?;

        let mut content = String::new();
        let mut tool_calls = Vec::new();
        for block in parsed.content {
            match block {
                AnthropicContentBlock::Text { text } => content.push_str(&text),
                AnthropicContentBlock::ToolUse { id, name, input } => {
                    tool_calls.push(ToolCallRequest {
                        id,
                        name,
                        arguments: input,
                    });
                }
            }
        }

        Ok(NormalizedChatResponse {
            content,
            tool_calls,
            finish_reason: parsed.stop_reason.unwrap_or_else(|| "end_turn".into()),
            usage: TokenUsage {
                input_tokens: parsed.usage.input_tokens,
                output_tokens: parsed.usage.output_tokens,
                is_estimated: false,
            },
        })
    }

    async fn stream_completion(
        &self,
        ctx: &AdapterCallContext,
        mut req: NormalizedChatRequest,
        tx: mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        req.stream = true;
        let base = ctx.base_url.trim_end_matches('/');
        let endpoint = format!("{base}/v1/messages");
        let client = verify_outbound_target(
            &endpoint,
            ProviderType::Anthropic,
            ctx.allow_private_endpoints,
        )
        .await?;

        let api_key = ctx
            .api_key
            .as_deref()
            .ok_or_else(|| ProviderError::AuthInvalid("Anthropic API key missing".into()))?;

        let resp = client
            .post(&endpoint)
            .timeout(ctx.timeout)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&self.build_body(&req))
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status = resp.status();
        let headers = resp.headers().clone();
        if !status.is_success() {
            let text = resp.text().await.map_err(map_reqwest_error)?;
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        let mut byte_stream = resp.bytes_stream();
        let mut line_buf = String::new();
        let mut content = String::new();
        let mut finish_reason = "end_turn".to_string();
        let mut input_tokens = 0u64;
        let mut output_tokens = 0u64;
        let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

        while let Some(chunk_res) = byte_stream.next().await {
            let chunk = chunk_res.map_err(map_reqwest_error)?;
            line_buf.push_str(&String::from_utf8_lossy(&chunk));

            while let Some(nl_pos) = line_buf.find('\n') {
                let raw_line = line_buf[..nl_pos].trim_end_matches('\r').to_string();
                line_buf.drain(..=nl_pos);

                let Some(data) = raw_line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() {
                    continue;
                }

                let ev: serde_json::Value = match serde_json::from_str(data) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let ev_type = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match ev_type {
                    "error" => {
                        let err_msg = ev
                            .pointer("/error/message")
                            .and_then(|v| v.as_str())
                            .or_else(|| ev.get("message").and_then(|v| v.as_str()))
                            .unwrap_or("Anthropic stream returned an error event");
                        let err_type = ev
                            .pointer("/error/type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("api_error");
                        if err_type == "overloaded_error" || err_type == "rate_limit_error" {
                            return Err(ProviderError::RateLimited {
                                retry_after_ms: None,
                                message: err_msg.to_string(),
                            });
                        }
                        return Err(ProviderError::ServerError {
                            status: 502,
                            message: format!("{err_type}: {err_msg}"),
                        });
                    }
                    "message_start" => {
                        if let Some(u) = ev
                            .pointer("/message/usage/input_tokens")
                            .and_then(|v| v.as_u64())
                        {
                            input_tokens = u;
                        }
                    }
                    "content_block_start" => {
                        let idx = ev.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        if let Some(cb) = ev.get("content_block")
                            && cb.get("type").and_then(|v| v.as_str()) == Some("tool_use")
                        {
                            let id = cb
                                .get("id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("call_0")
                                .to_string();
                            let name = cb
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            tool_acc.insert(idx, (id.clone(), name.clone(), String::new()));
                            let _ = tx.send(StreamChunk::ToolCallStarted { id, name }).await;
                        }
                    }
                    "content_block_delta" => {
                        let idx = ev.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        if let Some(delta) = ev.get("delta") {
                            match delta.get("type").and_then(|v| v.as_str()) {
                                Some("text_delta") => {
                                    if let Some(text_part) =
                                        delta.get("text").and_then(|v| v.as_str())
                                    {
                                        content.push_str(text_part);
                                        let _ = tx
                                            .send(StreamChunk::TextDelta(text_part.to_string()))
                                            .await;
                                    }
                                }
                                Some("input_json_delta") => {
                                    if let Some(json_part) =
                                        delta.get("partial_json").and_then(|v| v.as_str())
                                        && let Some(entry) = tool_acc.get_mut(&idx)
                                    {
                                        entry.2.push_str(json_part);
                                        let _ = tx
                                            .send(StreamChunk::ToolCallDelta {
                                                id: entry.0.clone(),
                                                arguments_delta: json_part.to_string(),
                                            })
                                            .await;
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "message_delta" => {
                        if let Some(sr) = ev.pointer("/delta/stop_reason").and_then(|v| v.as_str())
                        {
                            finish_reason = sr.to_string();
                        }
                        if let Some(out) =
                            ev.pointer("/usage/output_tokens").and_then(|v| v.as_u64())
                        {
                            output_tokens = out;
                        }
                    }
                    "message_stop" => {
                        let tu = TokenUsage {
                            input_tokens,
                            output_tokens,
                            is_estimated: false,
                        };
                        let _ = tx.send(StreamChunk::Usage(tu)).await;
                        let _ = tx
                            .send(StreamChunk::Done {
                                finish_reason: finish_reason.clone(),
                            })
                            .await;
                    }
                    _ => {}
                }
            }
        }

        let tool_calls = tool_acc
            .into_values()
            .map(|(id, name, args_str)| {
                let arguments = if args_str.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&args_str)
                        .unwrap_or(serde_json::json!({ "_raw": args_str }))
                };
                ToolCallRequest {
                    id,
                    name,
                    arguments,
                }
            })
            .collect();

        Ok(NormalizedChatResponse {
            content,
            tool_calls,
            finish_reason,
            usage: TokenUsage {
                input_tokens,
                output_tokens,
                is_estimated: false,
            },
        })
    }

    async fn health_check(&self, ctx: &AdapterCallContext) -> Result<u64, ProviderError> {
        let base = ctx.base_url.trim_end_matches('/');
        let endpoint = format!("{base}/v1/models");
        let client = verify_outbound_target(
            &endpoint,
            ProviderType::Anthropic,
            ctx.allow_private_endpoints,
        )
        .await?;

        let api_key = ctx
            .api_key
            .as_deref()
            .ok_or_else(|| ProviderError::AuthInvalid("Anthropic API key missing".into()))?;

        let started = Instant::now();
        let resp = client
            .get(&endpoint)
            .timeout(ctx.timeout)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let status = resp.status();
        let headers = resp.headers().clone();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }
        Ok(started.elapsed().as_millis() as u64)
    }
}

#[derive(Deserialize)]
struct AnthropicMessageResponse {
    content: Vec<AnthropicContentBlock>,
    stop_reason: Option<String>,
    usage: AnthropicUsage,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicContentBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
}

#[derive(Deserialize)]
struct AnthropicUsage {
    input_tokens: u64,
    output_tokens: u64,
}

fn split_image_data_uri<'a>(
    raw: &'a str,
    mime_hint: Option<&'a str>,
) -> Option<(&'a str, &'a str)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        let (header, b64) = rest.split_once(";base64,")?;
        let media = header
            .split(';')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(mime_hint)
            .unwrap_or("image/png");
        return Some((media, b64));
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.is_empty() {
        return None;
    }
    Some((mime_hint.unwrap_or("image/png"), trimmed))
}
