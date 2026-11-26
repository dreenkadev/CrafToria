use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::core::types::ProviderType;
use crate::providers::adapters::{AdapterCallContext, ProviderAdapter};
use crate::providers::types::{
    NormalizedChatRequest, NormalizedChatResponse, ProviderError, StreamChunk, TokenUsage,
    ToolCallRequest,
};

#[derive(Debug, Clone)]
pub enum MockTurn {
    Text {
        deltas: Vec<String>,
        usage: TokenUsage,
        delay_per_delta: Duration,
    },
    ToolCalls {
        text_prefix: Option<String>,
        calls: Vec<ToolCallRequest>,
        usage: TokenUsage,
    },
    Error(ProviderError),
    SleepThenError {
        delay: Duration,
        error: ProviderError,
    },
}

/// Deterministic `MockProviderAdapter` (`CRAFTORIA-TESTING-STRATEGY` Section 5 & 18)
/// supporting scripted text deltas, tool calls, timeouts, rate limits, and request capture.
#[derive(Clone)]
pub struct MockProviderAdapter {
    provider_type: ProviderType,
    turns: Arc<Mutex<VecDeque<MockTurn>>>,
    recorded_requests: Arc<Mutex<Vec<NormalizedChatRequest>>>,
    health_result: Arc<Mutex<Result<u64, ProviderError>>>,
}

impl Default for MockProviderAdapter {
    fn default() -> Self {
        Self::new(ProviderType::Custom)
    }
}

impl MockProviderAdapter {
    pub fn new(provider_type: ProviderType) -> Self {
        Self {
            provider_type,
            turns: Arc::new(Mutex::new(VecDeque::new())),
            recorded_requests: Arc::new(Mutex::new(Vec::new())),
            health_result: Arc::new(Mutex::new(Ok(1))),
        }
    }

    pub fn push_turn(&self, turn: MockTurn) {
        self.turns.lock().expect("mock turns lock").push_back(turn);
    }

    pub fn push_text(&self, text: impl Into<String>) {
        self.push_turn(MockTurn::Text {
            deltas: vec![text.into()],
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                is_estimated: false,
            },
            delay_per_delta: Duration::ZERO,
        });
    }

    pub fn recorded_requests(&self) -> Vec<NormalizedChatRequest> {
        self.recorded_requests
            .lock()
            .expect("mock recorded lock")
            .clone()
    }

    pub fn set_health(&self, res: Result<u64, ProviderError>) {
        *self.health_result.lock().expect("mock health lock") = res;
    }

    fn next_turn(&self) -> Result<MockTurn, ProviderError> {
        self.turns
            .lock()
            .expect("mock turns lock")
            .pop_front()
            .ok_or_else(|| ProviderError::Unavailable("no scripted turns remaining in mock".into()))
    }
}

#[async_trait]
impl ProviderAdapter for MockProviderAdapter {
    fn provider_type(&self) -> ProviderType {
        self.provider_type
    }

    async fn chat_completion(
        &self,
        _ctx: &AdapterCallContext,
        req: NormalizedChatRequest,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        self.recorded_requests
            .lock()
            .expect("mock recorded lock")
            .push(req);

        match self.next_turn()? {
            MockTurn::Text { deltas, usage, .. } => Ok(NormalizedChatResponse {
                content: deltas.concat(),
                tool_calls: Vec::new(),
                finish_reason: "stop".into(),
                usage,
            }),
            MockTurn::ToolCalls {
                text_prefix,
                calls,
                usage,
            } => Ok(NormalizedChatResponse {
                content: text_prefix.unwrap_or_default(),
                tool_calls: calls,
                finish_reason: "tool_calls".into(),
                usage,
            }),
            MockTurn::Error(err) => Err(err),
            MockTurn::SleepThenError { delay, error } => {
                tokio::time::sleep(delay).await;
                Err(error)
            }
        }
    }

    async fn stream_completion(
        &self,
        _ctx: &AdapterCallContext,
        req: NormalizedChatRequest,
        tx: mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError> {
        self.recorded_requests
            .lock()
            .expect("mock recorded lock")
            .push(req);

        match self.next_turn()? {
            MockTurn::Text {
                deltas,
                usage,
                delay_per_delta,
            } => {
                let mut content = String::new();
                for d in deltas {
                    if !delay_per_delta.is_zero() {
                        tokio::time::sleep(delay_per_delta).await;
                    }
                    content.push_str(&d);
                    let _ = tx.send(StreamChunk::TextDelta(d)).await;
                }
                let _ = tx.send(StreamChunk::Usage(usage)).await;
                let _ = tx
                    .send(StreamChunk::Done {
                        finish_reason: "stop".into(),
                    })
                    .await;
                Ok(NormalizedChatResponse {
                    content,
                    tool_calls: Vec::new(),
                    finish_reason: "stop".into(),
                    usage,
                })
            }
            MockTurn::ToolCalls {
                text_prefix,
                calls,
                usage,
            } => {
                let mut content = String::new();
                if let Some(prefix) = text_prefix {
                    content.push_str(&prefix);
                    let _ = tx.send(StreamChunk::TextDelta(prefix)).await;
                }
                for tc in &calls {
                    let _ = tx
                        .send(StreamChunk::ToolCallStarted {
                            id: tc.id.clone(),
                            name: tc.name.clone(),
                        })
                        .await;
                    let args_str = serde_json::to_string(&tc.arguments).unwrap_or_default();
                    let _ = tx
                        .send(StreamChunk::ToolCallDelta {
                            id: tc.id.clone(),
                            arguments_delta: args_str,
                        })
                        .await;
                }
                let _ = tx.send(StreamChunk::Usage(usage)).await;
                let _ = tx
                    .send(StreamChunk::Done {
                        finish_reason: "tool_calls".into(),
                    })
                    .await;
                Ok(NormalizedChatResponse {
                    content,
                    tool_calls: calls,
                    finish_reason: "tool_calls".into(),
                    usage,
                })
            }
            MockTurn::Error(err) => Err(err),
            MockTurn::SleepThenError { delay, error } => {
                tokio::time::sleep(delay).await;
                Err(error)
            }
        }
    }

    async fn health_check(&self, _ctx: &AdapterCallContext) -> Result<u64, ProviderError> {
        self.health_result.lock().expect("mock health lock").clone()
    }
}
