use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::runtime::ActiveTaskRegistry;
use crate::channels::ChannelManager;
use crate::core::error::Result;
use crate::core::ids::new_id;
use crate::core::types::{ProviderHealth, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::providers::{ProviderRegistry, ProviderRouter};
use crate::storage::Database;
use crate::tools::{BrowserManager, McpManager, ProcessManager};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeMetricsSnapshot {
    pub active_tasks: usize,
    pub running_tasks_db: i64,
    pub paused_or_waiting_tasks: i64,
    pub active_subagents: i64,
    pub active_processes: usize,
    pub active_browser_sessions: usize,
    pub ws_clients: u64,
    pub write_queue_depth: usize,
    pub event_bus_subscribers: usize,
    pub recent_errors_1h: i64,
    pub uptime_sec: u64,
    pub process_memory_rss_bytes: Option<u64>,
    pub cpu_cores: Option<usize>,
    pub collected_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubsystemHealthReport {
    pub overall_status: String,
    pub database: String,
    pub providers: Vec<Value>,
    pub mcp_servers: Vec<Value>,
    pub channels: Vec<Value>,
    pub degraded_components: Vec<String>,
    pub checked_at: String,
}

/// RAII guard tracking active authenticated WebSocket client connections (`K4`, `AC-K4-001`).
pub struct WsClientGuard {
    counter: Arc<AtomicU64>,
}

impl Drop for WsClientGuard {
    fn drop(&mut self) {
        let prev = self.counter.fetch_sub(1, Ordering::SeqCst);
        debug_assert!(prev > 0, "ws_clients underflow");
    }
}

/// Lightweight runtime metrics counter & subsystem health monitor (`K4`, `K8`).
#[derive(Clone)]
pub struct RuntimeMonitor {
    started_at: Instant,
    ws_clients: Arc<AtomicU64>,
    last_overall_health: Arc<Mutex<Option<String>>>,
    last_metrics: Arc<RwLock<Option<RuntimeMetricsSnapshot>>>,
}

impl RuntimeMonitor {
    pub fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            ws_clients: Arc::new(AtomicU64::new(0)),
            last_overall_health: Arc::new(Mutex::new(None)),
            last_metrics: Arc::new(RwLock::new(None)),
        }
    }

    pub fn track_ws_client(&self) -> WsClientGuard {
        self.ws_clients.fetch_add(1, Ordering::SeqCst);
        WsClientGuard {
            counter: self.ws_clients.clone(),
        }
    }

    pub fn ws_client_count(&self) -> u64 {
        self.ws_clients.load(Ordering::Relaxed)
    }

    pub fn cached_metrics(&self) -> Option<RuntimeMetricsSnapshot> {
        self.last_metrics
            .read()
            .expect("metrics cache rwlock")
            .clone()
    }

    pub async fn collect_metrics(
        &self,
        db: &Database,
        steering: &ActiveTaskRegistry,
        process_manager: &ProcessManager,
        browser_manager: &BrowserManager,
        events: &EventBus,
    ) -> Result<RuntimeMetricsSnapshot> {
        let active_tasks = steering.active_count().await;
        let running_tasks_db: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tasks WHERE status IN ('CREATED', 'PLANNING', 'RUNNING')",
        )
        .fetch_one(db.read_pool())
        .await
        .unwrap_or(0);

        let paused_or_waiting_tasks: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tasks WHERE status IN ('PAUSED', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
        )
        .fetch_one(db.read_pool())
        .await
        .unwrap_or(0);

        let active_subagents: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM subagent_runs WHERE status IN ('CREATED', 'RUNNING', 'PAUSED', 'WAITING_FOR_INPUT', 'AWAITING_APPROVAL')",
        )
        .fetch_one(db.read_pool())
        .await
        .unwrap_or(0);

        let cutoff = (chrono::Utc::now() - chrono::Duration::hours(1))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let recent_errors_1h: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM error_records WHERE created_at >= ?")
                .bind(&cutoff)
                .fetch_one(db.read_pool())
                .await
                .unwrap_or(0);

        let snap = RuntimeMetricsSnapshot {
            active_tasks,
            running_tasks_db,
            paused_or_waiting_tasks,
            active_subagents,
            active_processes: process_manager.active_count(),
            active_browser_sessions: browser_manager.active_session_count().await,
            ws_clients: self.ws_client_count(),
            write_queue_depth: db.write_queue_depth(),
            event_bus_subscribers: events.subscriber_count(),
            recent_errors_1h,
            uptime_sec: self.started_at.elapsed().as_secs(),
            process_memory_rss_bytes: read_process_rss_bytes(),
            cpu_cores: std::thread::available_parallelism().ok().map(|n| n.get()),
            collected_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        };
        *self.last_metrics.write().expect("metrics cache rwlock") = Some(snap.clone());
        Ok(snap)
    }

    pub async fn evaluate_health(
        &self,
        db: &Database,
        providers_registry: &ProviderRegistry,
        provider_router: &ProviderRouter,
        mcp_manager: &McpManager,
        channels: &ChannelManager,
        events: &EventBus,
        probe_providers: bool,
    ) -> SubsystemHealthReport {
        let db_ok = db.ping().await.is_ok();
        let mut degraded_components = Vec::new();
        if !db_ok {
            degraded_components.push("database".to_string());
        }

        let mut provider_views = Vec::new();
        let providers = providers_registry
            .list_providers()
            .await
            .unwrap_or_default();
        for mut p in providers {
            if probe_providers && p.enabled {
                let res = tokio::time::timeout(
                    Duration::from_secs(2),
                    provider_router.test_provider_health(&p.id),
                )
                .await;
                let next_health = match res {
                    Ok(Ok((h, _))) => h,
                    Ok(Err(_)) | Err(_) => ProviderHealth::Unreachable,
                };
                if next_health != p.health_status {
                    let _ = providers_registry.update_health(&p.id, next_health).await;
                    p.health_status = next_health;
                }
            }
            let h_str = p.health_status.as_str().to_string();
            if p.enabled
                && matches!(
                    p.health_status,
                    ProviderHealth::Degraded | ProviderHealth::Unreachable
                )
            {
                degraded_components.push(format!("provider:{}", p.name));
            }
            provider_views.push(serde_json::json!({
                "id": p.id,
                "name": p.name,
                "provider_type": p.provider_type,
                "health": h_str,
                "enabled": p.enabled,
            }));
        }

        let mcp_servers = mcp_manager
            .list_servers()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|m| {
                if m.enabled
                    && m.trust_approved
                    && (m.health_status == "degraded"
                        || m.health_status == "error"
                        || m.health_status == "unhealthy")
                {
                    degraded_components.push(format!("mcp:{}", m.name));
                }
                serde_json::json!({
                    "id": m.id,
                    "name": m.name,
                    "transport_type": m.transport_type,
                    "trust_approved": m.trust_approved,
                    "health": m.health_status,
                    "enabled": m.enabled,
                })
            })
            .collect::<Vec<_>>();

        let channel_views = channels
            .list_channels()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|c| {
                if c.enabled
                    && matches!(
                        c.health_status.as_str(),
                        "disconnected" | "degraded" | "error"
                    )
                {
                    degraded_components.push(format!("channel:{}", c.id));
                }
                serde_json::json!({
                    "id": c.id,
                    "channel_type": c.channel_type,
                    "name": c.name,
                    "enabled": c.enabled,
                    "health_status": c.health_status,
                })
            })
            .collect::<Vec<_>>();

        let overall_status = if !db_ok {
            "unhealthy".to_string()
        } else if !degraded_components.is_empty() {
            "degraded".to_string()
        } else {
            "healthy".to_string()
        };

        let prev_opt = {
            let mut guard = self.last_overall_health.lock().expect("health lock");
            let prev = guard.clone();
            if prev.as_deref() != Some(overall_status.as_str()) {
                *guard = Some(overall_status.clone());
                prev
            } else {
                Some(overall_status.clone())
            }
        };

        if let Some(prev) = prev_opt
            && prev != overall_status
        {
            events.publish(EventEnvelope::new(
                "system.health_changed",
                "observability",
                SourceDomain::Infra,
                "system",
                format!("cor_hlth_{}", new_id()),
                None,
                serde_json::json!({
                    "previous_status": prev,
                    "status": overall_status,
                    "database": if db_ok { "healthy" } else { "unhealthy" },
                    "degraded_components": degraded_components,
                }),
            ));
        }

        SubsystemHealthReport {
            overall_status,
            database: if db_ok { "healthy" } else { "unhealthy" }.to_string(),
            providers: provider_views,
            mcp_servers,
            channels: channel_views,
            degraded_components,
            checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        }
    }
}

/// Lightweight best-effort OS process RSS lookup (`K4`). Returns `None` gracefully on unsupported platforms.
pub fn read_process_rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    let kb_str = rest.split_whitespace().next()?;
                    if let Ok(kb) = kb_str.parse::<u64>() {
                        return Some(kb * 1024);
                    }
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k4_ws_client_guard_tracks_and_decrements_atomically() {
        let monitor = RuntimeMonitor::new(Instant::now());
        assert_eq!(monitor.ws_client_count(), 0);
        let g1 = monitor.track_ws_client();
        let g2 = monitor.track_ws_client();
        assert_eq!(monitor.ws_client_count(), 2);
        drop(g1);
        assert_eq!(monitor.ws_client_count(), 1);
        drop(g2);
        assert_eq!(monitor.ws_client_count(), 0);
    }
}
