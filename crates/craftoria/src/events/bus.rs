use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::core::{new_uuid, now_utc_rfc3339};

/// Internal Event Bus envelope matching `CRAFTORIA-API-CONTRACT.md` Section 17
/// and `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` Section 5.4.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventEnvelope {
    pub event_id: String,
    pub event_type: String,
    pub event_version: u32,
    pub occurred_at: String,
    pub producer: String,
    pub correlation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<String>,
    pub aggregate_id: String,
    pub payload: serde_json::Value,
}

impl EventEnvelope {
    pub fn new(
        event_type: impl Into<String>,
        producer: impl Into<String>,
        correlation_id: impl Into<String>,
        causation_id: Option<String>,
        aggregate_id: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            event_id: new_uuid(),
            event_type: event_type.into(),
            event_version: 1,
            occurred_at: now_utc_rfc3339(),
            producer: producer.into(),
            correlation_id: correlation_id.into(),
            causation_id,
            aggregate_id: aggregate_id.into(),
            payload,
        }
    }
}

/// Bounded in-process broadcast bus (`tokio::sync::broadcast`).
///
/// Slow or absent consumers never block domain services.
#[derive(Debug, Clone)]
pub struct EventBus {
    sender: broadcast::Sender<EventEnvelope>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(capacity.max(16));
        Self { sender }
    }

    pub fn publish(&self, event: EventEnvelope) {
        let event_type = event.event_type.clone();
        let aggregate_id = event.aggregate_id.clone();
        let correlation_id = event.correlation_id.clone();
        match self.sender.send(event) {
            Ok(receivers) => {
                tracing::debug!(
                    event_type = %event_type,
                    aggregate_id = %aggregate_id,
                    correlation_id = %correlation_id,
                    receivers,
                    "published domain event"
                );
            }
            Err(_) => {
                tracing::debug!(
                    event_type = %event_type,
                    aggregate_id = %aggregate_id,
                    correlation_id = %correlation_id,
                    "published domain event with no active subscribers"
                );
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.sender.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}
