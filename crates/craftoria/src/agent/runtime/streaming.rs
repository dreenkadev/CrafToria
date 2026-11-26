use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::events::{EventBus, StreamFrame};
use crate::providers::StreamChunk;
use crate::security::SecretRedactor;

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
            while let Some(chunk) = rx.recv().await {
                let frame = match chunk {
                    StreamChunk::TextDelta(delta) => StreamFrame::TextDelta {
                        task_id: task_id.clone(),
                        session_id: session_id.clone(),
                        message_id: message_id.clone(),
                        delta: redactor.redact_str(&delta),
                        correlation_id: correlation_id.clone(),
                    },
                    StreamChunk::ToolCallStarted { id, name } => StreamFrame::ToolCallStarted {
                        task_id: task_id.clone(),
                        session_id: session_id.clone(),
                        message_id: message_id.clone(),
                        call_id: id,
                        tool_name: name,
                        correlation_id: correlation_id.clone(),
                    },
                    StreamChunk::ToolCallDelta {
                        id,
                        arguments_delta,
                    } => StreamFrame::ToolCallDelta {
                        task_id: task_id.clone(),
                        session_id: session_id.clone(),
                        message_id: message_id.clone(),
                        call_id: id,
                        arguments_delta,
                        correlation_id: correlation_id.clone(),
                    },
                    StreamChunk::Usage(_) => continue,
                    StreamChunk::Done { finish_reason } => StreamFrame::Completed {
                        task_id: task_id.clone(),
                        session_id: session_id.clone(),
                        message_id: message_id.clone(),
                        finish_reason,
                        correlation_id: correlation_id.clone(),
                    },
                };
                events.publish_stream(frame);
            }
        });

        (tx, handle)
    }
}
