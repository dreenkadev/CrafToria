use tokio::sync::broadcast;
use tracing::debug;

use crate::events::envelope::{EventEnvelope, StreamFrame};

/// In-process bounded Tokio EventBus (`CRAFTORIA-TECHNICAL-ARCHITECTURE` Section 11).
/// Slow/lagged subscribers never block Agent Runtime or Memory System execution.
#[derive(Debug, Clone)]
pub struct EventBus {
    domain_tx: broadcast::Sender<EventEnvelope>,
    stream_tx: broadcast::Sender<StreamFrame>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        let (domain_tx, _) = broadcast::channel(cap);
        let (stream_tx, _) = broadcast::channel(cap * 4);
        Self {
            domain_tx,
            stream_tx,
        }
    }

    /// Publish a committed domain event. Non-blocking; returns delivered receiver count.
    pub fn publish(&self, envelope: EventEnvelope) -> usize {
        match self.domain_tx.send(envelope) {
            Ok(n) => n,
            Err(_) => {
                debug!("no active EventBus domain subscribers");
                0
            }
        }
    }

    /// Publish a transient real-time streaming frame (`A8`).
    pub fn publish_stream(&self, frame: StreamFrame) -> usize {
        self.stream_tx.send(frame).unwrap_or(0)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.domain_tx.subscribe()
    }

    pub fn subscribe_stream(&self) -> broadcast::Receiver<StreamFrame> {
        self.stream_tx.subscribe()
    }

    pub fn subscriber_count(&self) -> usize {
        self.domain_tx.receiver_count()
    }
}
