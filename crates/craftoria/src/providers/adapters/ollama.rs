use std::time::Instant;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::core::ids::new_id;
use crate::core::types::{MessageRole, ProviderType};
use crate::providers::adapters::openai::{map_http_error, map_reqwest_error};
use crate::providers::adapters::{
    AdapterCallContext, AdapterCapabilities, ProviderAdapter, verify_outbound_target,
};
use crate::providers::types::{
    NormalizedChatRequest, NormalizedChatResponse, ProviderError, StreamChunk, TokenUsage,
    ToolCallRequest,
};

pub struct OllamaAdapter {
    _client: reqwest::Client,
}

impl OllamaAdapter {
    pub fn new(client: reqwest::Client) -> Self {
        Self { _client: client }
    }

    fn build_body(&self, req: &NormalizedChatRequest) -> serde_json::Value {
        let messages: Vec<serde_json::Value> = req
            .messages
            .iter()
            .map(|m| {
                let images: Vec<String> = m
                    .attachments
                    .iter()
                    .filter(|a| a.attachment_type == "image")
                    .filter_map(|a| {
                        let trimmed = a.data_or_url.trim();
                        if let Some((_, b64)) = trimmed.split_once(";base64,") {
                            Some(b64.to_string())
                        } else if !trimmed.starts_with("http://")
                            && !trimmed.starts_with("https://")
                            && !trimmed.is_empty()
                        {
                            Some(trimmed.to_string())
                        } else {
                            None
                        }
                    })
                    .collect();
                let mut obj = serde_json::json!({
                    "role": m.role.as_str(),
                    "content": m.content
                });
                if !images.is_empty() {
                    obj["images"] = serde_json::Value::Array(
                        images.into_iter().map(serde_json::Value::String).collect(),
                    );
                }
                if m.role == MessageRole::Assistant && !m.tool_calls.is_empty() {
                    obj["tool_calls"] = serde_json::Value::Array(
                        m.tool_calls
                            .iter()
                            .map(|tc| {
                                serde_json::json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": tc.arguments
                                    }
                                })
                            })
                            .collect(),
                    );
                }
                if m.role == MessageRole::Tool
                    && let Some(ref tc_id) = m.tool_call_id
                {
                    obj["tool_call_id"] = serde_json::Value::String(tc_id.clone());
                }
                obj
            })
            .collect();

        let mut body = serde_json::json!({
            "model": req.model_name,
            "messages": messages,
            "stream": req.stream,
        });

        let mut options = serde_json::Map::new();
        if let Some(temp) = req.temperature {
            options.insert("temperature".to_string(), serde_json::json!(temp));
        }
        if let Some(max_toks) = req.max_tokens {
            options.insert("num_predict".to_string(), serde_json::json!(max_toks));
        }
        if !options.is_empty() {
            body["options"] = serde_json::Value::Object(options);
        }

        if !req.tools.is_empty() {
            let tools: Vec<serde_json::Value> = req
                .tools
                .iter()
                .map(|t| {
                    serde_json::json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters_schema
                        }
                    })
                })
                .collect();
            body["tools"] = serde_json::Value::Array(tools);
        }

        body
    }
}

#[async_trait]
impl ProviderAdapter for OllamaAdapter {
    fn provider_type(&self) -> ProviderType {
        ProviderType::Ollama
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
        let endpoint = format!("{base}/api/chat");
        let client =
            verify_outbound_target(&endpoint, ProviderType::Ollama, ctx.allow_private_endpoints)
                .await?;

        let resp = client
            .post(&endpoint)
            .timeout(ctx.timeout)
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

        let parsed: OllamaChatChunk =
            serde_json::from_str(&text).map_err(|e| ProviderError::ServerError {
                status: 502,
                message: format!("malformed Ollama JSON: {e}"),
            })?;

        Ok(chunk_to_response(parsed))
    }

    async fn stream_completion(
        &self,
        ctx: &AdapterCallContext,
        mut req: NormalizedChatRequest,
        tx: mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        req.stream = true;
        let base = ctx.base_url.trim_end_matches('/');
        let endpoint = format!("{base}/api/chat");
        let client =
            verify_outbound_target(&endpoint, ProviderType::Ollama, ctx.allow_private_endpoints)
                .await?;

        let resp = client
            .post(&endpoint)
            .timeout(ctx.timeout)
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
        let mut tool_calls = Vec::new();
        let mut usage = TokenUsage::default();

        while let Some(chunk_res) = byte_stream.next().await {
            let chunk = chunk_res.map_err(map_reqwest_error)?;
            line_buf.push_str(&String::from_utf8_lossy(&chunk));

            while let Some(nl_pos) = line_buf.find('\n') {
                let raw_line = line_buf[..nl_pos].trim().to_string();
                line_buf.drain(..=nl_pos);
                if raw_line.is_empty() {
                    continue;
                }

                let parsed: OllamaChatChunk =
                    serde_json::from_str(&raw_line).map_err(|e| ProviderError::ServerError {
                        status: 502,
                        message: format!("malformed Ollama NDJSON chunk: {e}"),
                    })?;

                if let Some(msg) = parsed.message {
                    if !msg.content.is_empty() {
                        content.push_str(&msg.content);
                        let _ = tx.send(StreamChunk::TextDelta(msg.content)).await;
                    }
                    if let Some(calls) = msg.tool_calls {
                        for tc in calls {
                            let id = format!("ollama_{}", new_id());
                            let _ = tx
                                .send(StreamChunk::ToolCallStarted {
                                    id: id.clone(),
                                    name: tc.function.name.clone(),
                                })
                                .await;
                            tool_calls.push(ToolCallRequest {
                                id,
                                name: tc.function.name,
                                arguments: tc.function.arguments,
                            });
                        }
                    }
                }

                if parsed.done {
                    usage = TokenUsage {
                        input_tokens: parsed.prompt_eval_count.unwrap_or(0),
                        output_tokens: parsed.eval_count.unwrap_or(0),
                        is_estimated: parsed.prompt_eval_count.is_none(),
                    };
                    let _ = tx.send(StreamChunk::Usage(usage)).await;
                    let _ = tx
                        .send(StreamChunk::Done {
                            finish_reason: "stop".into(),
                        })
                        .await;
                }
            }
        }

        Ok(NormalizedChatResponse {
            content,
            tool_calls,
            finish_reason: "stop".into(),
            usage,
        })
    }

    async fn health_check(&self, ctx: &AdapterCallContext) -> Result<u64, ProviderError> {
        let base = ctx.base_url.trim_end_matches('/');
        let endpoint = format!("{base}/api/tags");
        let client =
            verify_outbound_target(&endpoint, ProviderType::Ollama, ctx.allow_private_endpoints)
                .await?;

        let started = Instant::now();
        let resp = client
            .get(&endpoint)
            .timeout(ctx.timeout)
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
struct OllamaChatChunk {
    message: Option<OllamaMessage>,
    #[serde(default)]
    done: bool,
    prompt_eval_count: Option<u64>,
    eval_count: Option<u64>,
}

#[derive(Deserialize)]
struct OllamaMessage {
    #[serde(default)]
    content: String,
    tool_calls: Option<Vec<OllamaToolCall>>,
}

#[derive(Deserialize)]
struct OllamaToolCall {
    function: OllamaToolFunction,
}

#[derive(Deserialize)]
struct OllamaToolFunction {
    name: String,
    arguments: serde_json::Value,
}

fn chunk_to_response(parsed: OllamaChatChunk) -> NormalizedChatResponse {
    let mut content = String::new();
    let mut tool_calls = Vec::new();
    if let Some(msg) = parsed.message {
        content = msg.content;
        if let Some(calls) = msg.tool_calls {
            for tc in calls {
                tool_calls.push(ToolCallRequest {
                    id: format!("ollama_{}", new_id()),
                    name: tc.function.name,
                    arguments: tc.function.arguments,
                });
            }
        }
    }
    NormalizedChatResponse {
        content,
        tool_calls,
        finish_reason: "stop".into(),
        usage: TokenUsage {
            input_tokens: parsed.prompt_eval_count.unwrap_or(0),
            output_tokens: parsed.eval_count.unwrap_or(0),
            is_estimated: parsed.prompt_eval_count.is_none(),
        },
    }
}
