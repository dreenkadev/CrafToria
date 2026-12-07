use std::collections::BTreeMap;
use std::time::Instant;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::core::types::{MessageRole, ProviderType};
use crate::multimodal::codec::{build_multipart_body, decode_base64};
use crate::providers::adapters::{
    AdapterCallContext, AdapterCapabilities, ProviderAdapter, verify_outbound_target,
};
use crate::providers::types::{
    AudioTranscriptionRequest, AudioTranscriptionResponse, ImageGenerationRequest,
    ImageGenerationResponse, NormalizedChatRequest, NormalizedChatResponse, ProviderError,
    SpeechSynthesisRequest, SpeechSynthesisResponse, StreamChunk, TokenUsage, ToolCallRequest,
};

pub struct OpenAiCompatibleAdapter {
    _client: reqwest::Client,
    provider_type: ProviderType,
}

impl OpenAiCompatibleAdapter {
    pub fn new(client: reqwest::Client, provider_type: ProviderType) -> Self {
        Self {
            _client: client,
            provider_type,
        }
    }

    fn build_request_body(&self, req: &NormalizedChatRequest) -> serde_json::Value {
        let messages: Vec<serde_json::Value> = req
            .messages
            .iter()
            .map(|m| match m.role {
                MessageRole::Tool => serde_json::json!({
                    "role": "tool",
                    "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": m.content,
                }),
                MessageRole::Assistant if !m.tool_calls.is_empty() => {
                    let calls: Vec<serde_json::Value> = m
                        .tool_calls
                        .iter()
                        .map(|tc| {
                            serde_json::json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into())
                                }
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "role": "assistant",
                        "content": if m.content.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(m.content.clone()) },
                        "tool_calls": calls
                    })
                }
                _ => {
                    if !m.attachments.is_empty() {
                        let mut parts = vec![serde_json::json!({ "type": "text", "text": m.content })];
                        for att in &m.attachments {
                            if att.attachment_type == "image" {
                                parts.push(serde_json::json!({
                                    "type": "image_url",
                                    "image_url": { "url": att.data_or_url }
                                }));
                            } else if att.attachment_type == "audio"
                                && let Some((fmt, b64)) = split_audio_data_uri(&att.data_or_url, att.mime_type.as_deref())
                            {
                                parts.push(serde_json::json!({
                                    "type": "input_audio",
                                    "input_audio": { "data": b64, "format": fmt }
                                }));
                            }
                        }
                        serde_json::json!({
                            "role": m.role.as_str(),
                            "content": parts
                        })
                    } else {
                        serde_json::json!({
                            "role": m.role.as_str(),
                            "content": m.content
                        })
                    }
                }
            })
            .collect();

        let mut body = serde_json::json!({
            "model": req.model_name,
            "messages": messages,
            "stream": req.stream,
        });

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

        if let Some(temp) = req.temperature {
            body["temperature"] = serde_json::json!(temp);
        }
        if let Some(max_tok) = req.max_tokens {
            body["max_tokens"] = serde_json::json!(max_tok);
        }
        if req.stream {
            body["stream_options"] = serde_json::json!({ "include_usage": true });
        }

        body
    }
}

#[async_trait]
impl ProviderAdapter for OpenAiCompatibleAdapter {
    fn provider_type(&self) -> ProviderType {
        self.provider_type
    }

    fn declared_capabilities(&self) -> AdapterCapabilities {
        match self.provider_type {
            ProviderType::Openai => AdapterCapabilities::all(),
            _ => AdapterCapabilities {
                streaming: true,
                tool_calling: true,
                vision: true,
                audio: false,
                image_gen: true,
                stt: true,
                tts: true,
            },
        }
    }

    async fn chat_completion(
        &self,
        ctx: &AdapterCallContext,
        mut req: NormalizedChatRequest,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        req.stream = false;
        let base = ctx.base_url.trim_end_matches('/');
        if base.is_empty() {
            return Err(ProviderError::InvalidRequest(
                "provider base_url is required".into(),
            ));
        }
        let endpoint = format!("{base}/chat/completions");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let builder = client
            .post(&endpoint)
            .timeout(ctx.timeout)
            .json(&self.build_request_body(&req));

        let resp = ctx
            .apply_auth_and_headers(builder)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.map_err(map_reqwest_error)?;

        if !status.is_success() {
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        parse_openai_completion_json(&text)
    }

    async fn stream_completion(
        &self,
        ctx: &AdapterCallContext,
        mut req: NormalizedChatRequest,
        tx: mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        req.stream = true;
        let base = ctx.base_url.trim_end_matches('/');
        if base.is_empty() {
            return Err(ProviderError::InvalidRequest(
                "provider base_url is required".into(),
            ));
        }
        let endpoint = format!("{base}/chat/completions");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let builder = client
            .post(&endpoint)
            .timeout(ctx.timeout)
            .json(&self.build_request_body(&req));

        let resp = ctx
            .apply_auth_and_headers(builder)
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
        let mut finish_reason = "stop".to_string();
        let mut usage: Option<TokenUsage> = None;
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
                if data == "[DONE]" {
                    let _ = tx
                        .send(StreamChunk::Done {
                            finish_reason: finish_reason.clone(),
                        })
                        .await;
                    break;
                }

                let parsed: OpenAiStreamChunk =
                    serde_json::from_str(data).map_err(|e| ProviderError::ServerError {
                        status: 502,
                        message: format!("malformed OpenAI SSE chunk: {e}"),
                    })?;

                if let Some(u) = parsed.usage {
                    let tu = TokenUsage {
                        input_tokens: u.prompt_tokens,
                        output_tokens: u.completion_tokens,
                        is_estimated: false,
                    };
                    usage = Some(tu);
                    let _ = tx.send(StreamChunk::Usage(tu)).await;
                }

                for choice in parsed.choices {
                    if let Some(fr) = choice.finish_reason {
                        finish_reason = fr;
                    }
                    if let Some(text_delta) = choice.delta.content
                        && !text_delta.is_empty()
                    {
                        content.push_str(&text_delta);
                        let _ = tx.send(StreamChunk::TextDelta(text_delta)).await;
                    }
                    if let Some(tc_deltas) = choice.delta.tool_calls {
                        for tc in tc_deltas {
                            let entry = tool_acc.entry(tc.index).or_insert_with(|| {
                                (
                                    tc.id
                                        .clone()
                                        .unwrap_or_else(|| format!("call_{}", tc.index)),
                                    String::new(),
                                    String::new(),
                                )
                            });
                            if let Some(id) = tc.id
                                && !id.is_empty()
                            {
                                entry.0 = id;
                            }
                            if let Some(func) = tc.function {
                                if let Some(name) = func.name
                                    && !name.is_empty()
                                {
                                    if entry.1.is_empty() {
                                        let _ = tx
                                            .send(StreamChunk::ToolCallStarted {
                                                id: entry.0.clone(),
                                                name: name.clone(),
                                            })
                                            .await;
                                    }
                                    entry.1.push_str(&name);
                                }
                                if let Some(args_part) = func.arguments
                                    && !args_part.is_empty()
                                {
                                    entry.2.push_str(&args_part);
                                    let _ = tx
                                        .send(StreamChunk::ToolCallDelta {
                                            id: entry.0.clone(),
                                            arguments_delta: args_part,
                                        })
                                        .await;
                                }
                            }
                        }
                    }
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

        let final_usage = usage.unwrap_or_else(|| estimate_usage(&req, &content));

        Ok(NormalizedChatResponse {
            content,
            tool_calls,
            finish_reason,
            usage: final_usage,
        })
    }

    async fn health_check(&self, ctx: &AdapterCallContext) -> Result<u64, ProviderError> {
        let base = ctx.base_url.trim_end_matches('/');
        if base.is_empty() {
            return Err(ProviderError::InvalidRequest(
                "provider base_url is required".into(),
            ));
        }
        let endpoint = format!("{base}/models");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let started = Instant::now();
        let builder = client.get(&endpoint).timeout(ctx.timeout);
        let resp = ctx
            .apply_auth_and_headers(builder)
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

    async fn generate_image(
        &self,
        ctx: &AdapterCallContext,
        req: ImageGenerationRequest,
    ) -> Result<ImageGenerationResponse, ProviderError> {
        let base = require_base_url(ctx)?;
        let endpoint = format!("{base}/images/generations");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let mut payload = serde_json::json!({
            "model": req.model_name,
            "prompt": req.prompt,
            "n": 1,
            "response_format": "b64_json",
        });
        if let Some(sz) = req.size.filter(|s| !s.trim().is_empty()) {
            payload["size"] = serde_json::json!(sz);
        }
        if let Some(style) = req.style.filter(|s| !s.trim().is_empty()) {
            payload["style"] = serde_json::json!(style);
        }

        let builder = client.post(&endpoint).timeout(ctx.timeout).json(&payload);
        let resp = ctx
            .apply_auth_and_headers(builder)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.map_err(map_reqwest_error)?;
        if !status.is_success() {
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        let parsed: OpenAiImageGenResponse =
            serde_json::from_str(&text).map_err(|e| ProviderError::ServerError {
                status: 502,
                message: format!("malformed image generation response JSON: {e}"),
            })?;
        let first = parsed
            .data
            .into_iter()
            .next()
            .ok_or_else(|| ProviderError::ServerError {
                status: 502,
                message: "image generation provider returned empty data array".into(),
            })?;

        let image_bytes = if let Some(b64) = first.b64_json {
            decode_base64(&b64).map_err(|e| ProviderError::ServerError {
                status: 502,
                message: format!("invalid base64 image payload from provider: {e}"),
            })?
        } else if let Some(img_url) = first.url {
            let img_client =
                verify_outbound_target(&img_url, self.provider_type, ctx.allow_private_endpoints)
                    .await?;
            let img_resp = img_client
                .get(&img_url)
                .timeout(ctx.timeout)
                .send()
                .await
                .map_err(map_reqwest_error)?;
            if !img_resp.status().is_success() {
                return Err(ProviderError::ServerError {
                    status: img_resp.status().as_u16(),
                    message: "failed to download generated image URL".into(),
                });
            }
            let bytes = img_resp.bytes().await.map_err(map_reqwest_error)?;
            if bytes.len() > 15 * 1024 * 1024 {
                return Err(ProviderError::InvalidRequest(
                    "generated image exceeds 15 MiB download cap".into(),
                ));
            }
            bytes.to_vec()
        } else {
            return Err(ProviderError::ServerError {
                status: 502,
                message: "image generation response missing both b64_json and url".into(),
            });
        };

        let est_in = ((req.prompt.len() / 4) as u64).max(1);
        Ok(ImageGenerationResponse {
            image_bytes,
            mime_type: "image/png".to_string(),
            revised_prompt: first.revised_prompt,
            usage: TokenUsage {
                input_tokens: est_in,
                output_tokens: 1000,
                is_estimated: true,
            },
        })
    }

    async fn transcribe_audio(
        &self,
        ctx: &AdapterCallContext,
        req: AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, ProviderError> {
        let base = require_base_url(ctx)?;
        let endpoint = format!("{base}/audio/transcriptions");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let mut fields: Vec<(&str, &str)> = vec![("model", req.model_name.as_str())];
        if let Some(lang) = req.language.as_deref().filter(|s| !s.trim().is_empty()) {
            fields.push(("language", lang));
        }
        if let Some(prompt) = req.prompt.as_deref().filter(|s| !s.trim().is_empty()) {
            fields.push(("prompt", prompt));
        }
        let (content_type, body) = build_multipart_body(
            &fields,
            ("file", &req.filename, &req.mime_type, &req.audio_bytes),
        );

        let builder = client
            .post(&endpoint)
            .timeout(ctx.timeout)
            .header("content-type", content_type)
            .body(body);
        let resp = ctx
            .apply_auth_and_headers(builder)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.map_err(map_reqwest_error)?;
        if !status.is_success() {
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        let parsed: OpenAiSttResponse =
            serde_json::from_str(&text).map_err(|e| ProviderError::ServerError {
                status: 502,
                message: format!("malformed transcription response JSON: {e}"),
            })?;
        let out_tokens = ((parsed.text.len() / 4) as u64).max(1);
        let in_tokens = ((req.audio_bytes.len() / 1024) as u64).max(1);

        Ok(AudioTranscriptionResponse {
            text: parsed.text,
            language: parsed.language,
            duration_secs: parsed.duration,
            usage: TokenUsage {
                input_tokens: in_tokens,
                output_tokens: out_tokens,
                is_estimated: true,
            },
        })
    }

    async fn synthesize_speech(
        &self,
        ctx: &AdapterCallContext,
        req: SpeechSynthesisRequest,
    ) -> Result<SpeechSynthesisResponse, ProviderError> {
        let base = require_base_url(ctx)?;
        let endpoint = format!("{base}/audio/speech");
        let client =
            verify_outbound_target(&endpoint, self.provider_type, ctx.allow_private_endpoints)
                .await?;

        let payload = serde_json::json!({
            "model": req.model_name,
            "input": req.text,
            "voice": req.voice,
            "response_format": req.format,
        });
        let builder = client.post(&endpoint).timeout(ctx.timeout).json(&payload);
        let resp = ctx
            .apply_auth_and_headers(builder)
            .send()
            .await
            .map_err(map_reqwest_error)?;
        let status = resp.status();
        let headers = resp.headers().clone();
        if !status.is_success() {
            let text = resp.text().await.map_err(map_reqwest_error)?;
            return Err(map_http_error(status.as_u16(), &headers, &text));
        }

        let bytes = resp.bytes().await.map_err(map_reqwest_error)?;
        if bytes.is_empty() {
            return Err(ProviderError::ServerError {
                status: 502,
                message: "TTS provider returned empty audio payload".into(),
            });
        }
        let mime_type = match req.format.as_str() {
            "wav" => "audio/wav",
            "ogg" => "audio/ogg",
            _ => "audio/mpeg",
        };
        let est_in = ((req.text.len() / 4) as u64).max(1);
        Ok(SpeechSynthesisResponse {
            audio_bytes: bytes.to_vec(),
            mime_type: mime_type.to_string(),
            format: req.format,
            usage: TokenUsage {
                input_tokens: est_in,
                output_tokens: ((bytes.len() / 1024) as u64).max(1),
                is_estimated: true,
            },
        })
    }
}

fn require_base_url(ctx: &AdapterCallContext) -> Result<&str, ProviderError> {
    let base = ctx.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(ProviderError::InvalidRequest(
            "provider base_url is required".into(),
        ));
    }
    Ok(base)
}

fn split_audio_data_uri<'a>(
    raw: &'a str,
    mime_hint: Option<&str>,
) -> Option<(&'static str, &'a str)> {
    let payload = if let Some(rest) = raw.strip_prefix("data:") {
        let (_, data) = rest.split_once(";base64,")?;
        data
    } else {
        raw
    };
    let mime_lower = mime_hint
        .or_else(|| raw.strip_prefix("data:").and_then(|r| r.split(';').next()))
        .unwrap_or("audio/wav")
        .to_ascii_lowercase();
    let fmt = if mime_lower.contains("mp3") || mime_lower.contains("mpeg") {
        "mp3"
    } else if mime_lower.contains("wav") {
        "wav"
    } else {
        return None;
    };
    Some((fmt, payload))
}

#[derive(Deserialize)]
struct OpenAiImageGenResponse {
    data: Vec<OpenAiImageData>,
}

#[derive(Deserialize)]
struct OpenAiImageData {
    b64_json: Option<String>,
    url: Option<String>,
    revised_prompt: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiSttResponse {
    text: String,
    language: Option<String>,
    duration: Option<f64>,
}

#[derive(Deserialize)]
struct OpenAiCompletionResponse {
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    message: OpenAiRespMessage,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiRespMessage {
    content: Option<String>,
    tool_calls: Option<Vec<OpenAiRespToolCall>>,
}

#[derive(Deserialize)]
struct OpenAiRespToolCall {
    id: String,
    function: OpenAiRespFunction,
}

#[derive(Deserialize)]
struct OpenAiRespFunction {
    name: String,
    arguments: String,
}

#[derive(Deserialize)]
struct OpenAiUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
}

#[derive(Deserialize)]
struct OpenAiStreamChunk {
    choices: Vec<OpenAiStreamChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Deserialize)]
struct OpenAiStreamChoice {
    delta: OpenAiStreamDelta,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiStreamDelta {
    content: Option<String>,
    tool_calls: Option<Vec<OpenAiStreamToolCallDelta>>,
}

#[derive(Deserialize)]
struct OpenAiStreamToolCallDelta {
    index: usize,
    id: Option<String>,
    function: Option<OpenAiStreamFunctionDelta>,
}

#[derive(Deserialize)]
struct OpenAiStreamFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

fn parse_openai_completion_json(raw: &str) -> Result<NormalizedChatResponse, ProviderError> {
    let parsed: OpenAiCompletionResponse =
        serde_json::from_str(raw).map_err(|e| ProviderError::ServerError {
            status: 502,
            message: format!("malformed OpenAI response JSON: {e}"),
        })?;

    let first = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| ProviderError::ServerError {
            status: 502,
            message: "OpenAI response contained zero choices".into(),
        })?;

    let content = first.message.content.unwrap_or_default();
    let tool_calls = first
        .message
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .map(|tc| {
            let arguments = if tc.function.arguments.trim().is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&tc.function.arguments)
                    .unwrap_or(serde_json::json!({ "_raw": tc.function.arguments }))
            };
            ToolCallRequest {
                id: tc.id,
                name: tc.function.name,
                arguments,
            }
        })
        .collect();

    let usage = match parsed.usage {
        Some(u) => TokenUsage {
            input_tokens: u.prompt_tokens,
            output_tokens: u.completion_tokens,
            is_estimated: false,
        },
        None => TokenUsage {
            input_tokens: 0,
            output_tokens: ((content.len() as u64) / 4).max(1),
            is_estimated: true,
        },
    };

    Ok(NormalizedChatResponse {
        content,
        tool_calls,
        finish_reason: first.finish_reason.unwrap_or_else(|| "stop".into()),
        usage,
    })
}

fn estimate_usage(req: &NormalizedChatRequest, output: &str) -> TokenUsage {
    let in_chars: usize = req.messages.iter().map(|m| m.content.len()).sum();
    TokenUsage {
        input_tokens: ((in_chars / 4) as u64).max(1),
        output_tokens: ((output.len() / 4) as u64).max(1),
        is_estimated: true,
    }
}

pub(crate) fn map_reqwest_error(err: reqwest::Error) -> ProviderError {
    if err.is_timeout() {
        ProviderError::Timeout(err.to_string())
    } else {
        ProviderError::TransportError(err.to_string())
    }
}

pub(crate) fn map_http_error(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> ProviderError {
    let lower = body.to_lowercase();
    if status == 401 || status == 403 {
        return ProviderError::AuthInvalid(format!("HTTP {status}: authentication failed"));
    }
    if status == 408 {
        return ProviderError::Timeout("HTTP 408 request timeout".to_string());
    }
    if status == 429 {
        let retry_after_ms = headers
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .map(|secs| secs * 1000);
        return ProviderError::RateLimited {
            retry_after_ms,
            message: "HTTP 429 rate limited".to_string(),
        };
    }
    if status == 400
        && (lower.contains("context_length")
            || lower.contains("maximum context")
            || lower.contains("too many tokens"))
    {
        return ProviderError::ContextExceeded(body.chars().take(300).collect());
    }
    if status >= 500 {
        return ProviderError::ServerError {
            status,
            message: body.chars().take(300).collect(),
        };
    }
    ProviderError::InvalidRequest(format!(
        "HTTP {status}: {}",
        body.chars().take(300).collect::<String>()
    ))
}
