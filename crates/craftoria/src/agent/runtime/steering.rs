use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, mpsc};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerAction {
    Redirect,
    Clarify,
    Cancel,
}

#[derive(Debug, Clone)]
pub enum SteeringSignal {
    Redirect(String),
    Clarify(String),
    Pause,
}

#[derive(Clone)]
pub struct ActiveTaskHandle {
    pub task_id: String,
    pub session_id: Option<String>,
    pub cancel_token: CancellationToken,
    pub steer_tx: mpsc::Sender<SteeringSignal>,
}

/// Tracks active Tokio task handles for `M3` Clarification and `M4` Session Steering (`redirect`/`clarify`/`cancel`).
#[derive(Clone, Default)]
pub struct ActiveTaskRegistry {
    by_task: Arc<RwLock<HashMap<String, ActiveTaskHandle>>>,
}

impl ActiveTaskRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register(
        &self,
        task_id: impl Into<String>,
        session_id: Option<String>,
    ) -> (
        CancellationToken,
        mpsc::Receiver<SteeringSignal>,
    ) {
        let task_id = task_id.into();
        let cancel_token = CancellationToken::new();
        let (steer_tx, steer_rx) = mpsc::channel(32);

        let handle = ActiveTaskHandle {
            task_id: task_id.clone(),
            session_id,
            cancel_token: cancel_token.clone(),
            steer_tx,
        };

        self.by_task.write().await.insert(task_id, handle);
        (cancel_token, steer_rx)
    }

    pub async fn unregister(&self, task_id: &str) {
        self.by_task.write().await.remove(task_id);
    }

    pub async fn get_by_task(&self, task_id: &str) -> Option<ActiveTaskHandle> {
        self.by_task.read().await.get(task_id).cloned()
    }

    pub async fn get_active_for_session(&self, session_id: &str) -> Option<ActiveTaskHandle> {
        self.by_task
            .read()
            .await
            .values()
            .find(|h| h.session_id.as_deref() == Some(session_id))
            .cloned()
    }

    pub async fn active_count(&self) -> usize {
        self.by_task.read().await.len()
    }

    pub async fn cancel_all(&self) {
        let handles: Vec<ActiveTaskHandle> = self.by_task.read().await.values().cloned().collect();
        for h in handles {
            h.cancel_token.cancel();
        }
    }
}
