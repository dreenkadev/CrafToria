use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::events::{EventBus, StreamFrame};
use crate::providers::StreamChunk;
use crate::security::SecretRedactor;
use crate::security::redaction::StreamingSecretRedactor;

/// Coordinates real-time `A8` streaming to WebSocket subscribers via `EventBus`
/// without tying provider stream consumption or `A10` persistence to WebSocket client liveness.
pub struct StreamCoordinator;

impl StreamCoordinator {
    pub fn spawn_forwarder(
        events: EventBus,
        redactor: SecretRedactor,
        task_id: String,
        session_id: Option<String>,
        message_id: String,
        model_id: String,
        correlation_id: String,
    ) -> (mpsc::Sender<StreamChunk>, JoinHandle<()>) {
        let (tx, mut rx) = mpsc::channel::<StreamChunk>(128);

        events.publish_stream(StreamFrame::Started {
            task_id: task_id.clone(),
            session_id: session_id.clone(),
            message_id: message_id.clone(),
            model_id,
            correlation_id: correlation_id.clone(),
        });

        let handle = tokio::spawn(async move {
            let mut text_redactor = StreamingSecretRedactor::new(redactor.clone());
            let mut arg_redactors: std::collections::HashMap<String, StreamingSecretRedactor> =
                std::collections::HashMap::new();
            while let Some(chunk) = rx.recv().await {
                match chunk {
                    StreamChunk::TextDelta(delta) => {
                        let safe = text_redactor.push(&delta);
                        if !safe.is_empty() {
                            events.publish_stream(StreamFrame::TextDelta {
                                task_id: task_id.clone(),
                                session_id: session_id.clone(),
                                message_id: message_id.clone(),
                                delta: safe,
                                correlation_id: correlation_id.clone(),
                            });
                        }
                    }
                    StreamChunk::ToolCallStarted { id, name } => {
                        let flushed = text_redactor.finish();
                        if !flushed.is_empty() {
                            events.publish_stream(StreamFrame::TextDelta {
                                task_id: task_id.clone(),
                                session_id: session_id.clone(),
                                message_id: message_id.clone(),
                                delta: flushed,
                                correlation_id: correlation_id.clone(),
                            });
                        }
                        events.publish_stream(StreamFrame::ToolCallStarted {
                            task_id: task_id.clone(),
                            session_id: session_id.clone(),
                            message_id: message_id.clone(),
                            call_id: id,
                            tool_name: name,
                            correlation_id: correlation_id.clone(),
                        });
                    }
                    StreamChunk::ToolCallDelta {
                        id,
                        arguments_delta,
                    } => {
                        let safe = arg_redactors
                            .entry(id.clone())
                            .or_insert_with(|| StreamingSecretRedactor::new(redactor.clone()))
                            .push(&arguments_delta);
                        if !safe.is_empty() {
                            events.publish_stream(StreamFrame::ToolCallDelta {
                                task_id: task_id.clone(),
                                session_id: session_id.clone(),
                                message_id: message_id.clone(),
                                call_id: id,
                                arguments_delta: safe,
                                correlation_id: correlation_id.clone(),
                            });
                        }
                    }
                    StreamChunk::Usage(_) => continue,
                    StreamChunk::Done { finish_reason } => {
                        let flushed = text_redactor.finish();
                        if !flushed.is_empty() {
                            events.publish_stream(StreamFrame::TextDelta {
                                task_id: task_id.clone(),
                                session_id: session_id.clone(),
                                message_id: message_id.clone(),
                                delta: flushed,
                                correlation_id: correlation_id.clone(),
                            });
                        }
                        for (cid, mut ar) in arg_redactors.drain() {
                            let rest = ar.finish();
                            if !rest.is_empty() {
                                events.publish_stream(StreamFrame::ToolCallDelta {
                                    task_id: task_id.clone(),
                                    session_id: session_id.clone(),
                                    message_id: message_id.clone(),
                                    call_id: cid,
                                    arguments_delta: rest,
                                    correlation_id: correlation_id.clone(),
                                });
                            }
                        }
                        events.publish_stream(StreamFrame::Completed {
                            task_id: task_id.clone(),
                            session_id: session_id.clone(),
                            message_id: message_id.clone(),
                            finish_reason,
                            correlation_id: correlation_id.clone(),
                        });
                    }
                }
            }
            let flushed = text_redactor.finish();
            if !flushed.is_empty() {
                events.publish_stream(StreamFrame::TextDelta {
                    task_id: task_id.clone(),
                    session_id: session_id.clone(),
                    message_id: message_id.clone(),
                    delta: flushed,
                    correlation_id: correlation_id.clone(),
                });
            }
        });

        (tx, handle)
    }
}
