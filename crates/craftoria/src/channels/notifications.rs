use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::Row;
use tokio::sync::{Mutex, broadcast};

use crate::channels::models::{
    CreateNotificationInput, NotificationPreferences, NotificationRecord,
};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::redaction::SecretRedactor;
use crate::storage::{Database, insert_outbox_event};

const PREFS_SETTING_KEY: &str = "notifications.preferences";

/// Outbound alert emitted by `NotificationService` when eligible for external channel delivery (`H5`–`H8`).
#[derive(Debug, Clone)]
pub struct ChannelNotificationAlert {
    pub notification_id: String,
    pub category: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub target_ref: Option<String>,
    pub session_id: Option<String>,
}

/// Persistent alerting, preference filtering, and channel-dispatch service (`H8`).
#[derive(Clone)]
pub struct NotificationService {
    db: Database,
    events: EventBus,
    redactor: SecretRedactor,
    dedup_cache: Arc<Mutex<HashMap<String, Instant>>>,
    channel_alerts_tx: broadcast::Sender<ChannelNotificationAlert>,
}

impl NotificationService {
    pub fn new(db: Database, events: EventBus, redactor: SecretRedactor) -> Self {
        let (channel_alerts_tx, _) = broadcast::channel(256);
        Self {
            db,
            events,
            redactor,
            dedup_cache: Arc::new(Mutex::new(HashMap::new())),
            channel_alerts_tx,
        }
    }

    pub fn subscribe_channel_alerts(&self) -> broadcast::Receiver<ChannelNotificationAlert> {
        self.channel_alerts_tx.subscribe()
    }

    pub async fn get_preferences(&self) -> Result<NotificationPreferences> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT value_json FROM app_settings WHERE key = ?")
                .bind(PREFS_SETTING_KEY)
                .fetch_optional(self.db.read_pool())
                .await?;
        let prefs = match raw {
            Some(s) => serde_json::from_str::<NotificationPreferences>(&s).unwrap_or_default(),
            None => NotificationPreferences::default(),
        };
        Ok(prefs)
    }

    pub async fn update_preferences(
        &self,
        mut prefs: NotificationPreferences,
    ) -> Result<NotificationPreferences> {
        prefs.min_severity = normalize_severity(&prefs.min_severity)?.to_string();
        prefs.channel_min_severity = normalize_severity(&prefs.channel_min_severity)?.to_string();
        prefs.muted_categories = prefs
            .muted_categories
            .into_iter()
            .filter_map(|c| normalize_category_opt(&c).map(str::to_string))
            .collect();
        prefs.forward_categories = prefs
            .forward_categories
            .into_iter()
            .filter_map(|c| normalize_category_opt(&c).map(str::to_string))
            .collect();
        if prefs.dedup_window_secs > 86_400 {
            prefs.dedup_window_secs = 86_400;
        }

        let val_json = serde_json::to_string(&prefs).map_err(|e| {
            CraftoriaError::Internal(format!("serialize notification preferences: {e}"))
        })?;
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO app_settings (key, value_json, updated_at)
            VALUES (?, ?, ?)
            ON CONFLICT(key) DO UPDATE SET
                value_json = excluded.value_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(PREFS_SETTING_KEY)
        .bind(val_json)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        Ok(prefs)
    }

    pub async fn list_notifications(
        &self,
        unread_only: bool,
        category: Option<&str>,
        severity: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<NotificationRecord>, Option<String>, i64)> {
        let capped = limit.clamp(1, 100) as i64;
        if let Some(cat) = category {
            normalize_category_opt(cat).ok_or_else(|| {
                CraftoriaError::validation(
                    "INVALID_NOTIFICATION_CATEGORY",
                    format!("invalid notification category '{cat}'"),
                )
            })?;
        }
        if let Some(sev) = severity {
            normalize_severity(sev)?;
        }

        let unread_i = if unread_only { 1 } else { 0 };
        let rows = sqlx::query(
            r#"
            SELECT id, category, severity, title, body, target_ref, read_at, created_at
            FROM notifications
            WHERE (? = 0 OR read_at IS NULL)
              AND (? IS NULL OR category = ?)
              AND (? IS NULL OR severity = ?)
              AND (? IS NULL OR created_at < ?)
            ORDER BY created_at DESC, id DESC
            LIMIT ?
            "#,
        )
        .bind(unread_i)
        .bind(category)
        .bind(category)
        .bind(severity)
        .bind(severity)
        .bind(cursor)
        .bind(cursor)
        .bind(capped + 1)
        .fetch_all(self.db.read_pool())
        .await?;

        let unread_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE read_at IS NULL")
                .fetch_one(self.db.read_pool())
                .await?;

        let mut items: Vec<NotificationRecord> =
            rows.into_iter().map(row_to_notification).collect();
        let next_cursor = if items.len() as i64 > capped {
            items.pop();
            items.last().map(|n| n.created_at.clone())
        } else {
            None
        };

        Ok((items, next_cursor, unread_count))
    }

    pub async fn mark_read(&self, id: &str, correlation_id: &str) -> Result<NotificationRecord> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let existing = sqlx::query(
            "SELECT id, category, severity, title, body, target_ref, read_at, created_at FROM notifications WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(row) = existing else {
            tx.rollback().await?;
            return Err(CraftoriaError::not_found(
                "NOTIFICATION_NOT_FOUND",
                format!("notification '{id}' not found"),
            ));
        };

        let mut rec = row_to_notification(row);
        if rec.read_at.is_none() {
            sqlx::query("UPDATE notifications SET read_at = ? WHERE id = ?")
                .bind(&now)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            rec.read_at = Some(now.clone());
        }
        tx.commit().await?;

        self.events.publish(EventEnvelope::new(
            "notification.read",
            "notify-svc",
            SourceDomain::Infra,
            rec.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({ "notification_id": rec.id, "read_at": rec.read_at }),
        ));
        Ok(rec)
    }

    pub async fn mark_all_read(&self, correlation_id: &str) -> Result<u64> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("UPDATE notifications SET read_at = ? WHERE read_at IS NULL")
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        let affected = res.rows_affected();
        tx.commit().await?;

        if affected > 0 {
            self.events.publish(EventEnvelope::new(
                "notification.read_all",
                "notify-svc",
                SourceDomain::Infra,
                "notifications".to_string(),
                correlation_id.to_string(),
                None,
                serde_json::json!({ "marked_count": affected, "read_at": now }),
            ));
        }
        Ok(affected)
    }

    /// Persist and publish a structured notification obeying `NotificationPreferences`, dedup, and `I4` redaction (`H8`).
    pub async fn create_and_publish(
        &self,
        input: CreateNotificationInput,
    ) -> Result<Option<NotificationRecord>> {
        let category = normalize_category_opt(&input.category)
            .unwrap_or("system")
            .to_string();
        let severity = normalize_severity(&input.severity)
            .unwrap_or("info")
            .to_string();
        let prefs = self.get_preferences().await.unwrap_or_default();

        if !should_persist_notification(&prefs, &category, &severity) {
            return Ok(None);
        }

        let title = self.redactor.redact_str(&input.title);
        let body = self.redactor.redact_str(&input.body);

        if prefs.dedup_window_secs > 0 {
            let key = format!(
                "{category}:{}:{}:{title}",
                severity,
                input.target_ref.as_deref().unwrap_or("")
            );
            let now_inst = Instant::now();
            let window = Duration::from_secs(prefs.dedup_window_secs);
            let mut guard = self.dedup_cache.lock().await;
            guard.retain(|_, ts| now_inst.duration_since(*ts) < window);
            if guard.contains_key(&key) {
                return Ok(None);
            }
            if guard.len() < 1024 {
                guard.insert(key, now_inst);
            }
        }

        let id = format!("ntf_{}", new_id());
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&category)
        .bind(&severity)
        .bind(&title)
        .bind(&body)
        .bind(&input.target_ref)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let evt = EventEnvelope::new(
            "notification.created",
            "notify-svc",
            SourceDomain::Infra,
            id.clone(),
            input.correlation_id.clone(),
            None,
            serde_json::json!({
                "notification_id": id,
                "category": category,
                "severity": severity,
                "title": title,
                "body": body,
                "target_ref": input.target_ref,
                "action_url": derive_action_url(&category, input.target_ref.as_deref()),
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        self.events.publish(evt);
        self.maybe_forward_alert(
            &prefs,
            ChannelNotificationAlert {
                notification_id: id.clone(),
                category: category.clone(),
                severity: severity.clone(),
                title: title.clone(),
                body: body.clone(),
                target_ref: input.target_ref.clone(),
                session_id: input.session_id,
            },
        );

        Ok(Some(NotificationRecord {
            action_url: derive_action_url(&category, input.target_ref.as_deref()),
            id,
            category,
            severity,
            title,
            body,
            target_ref: input.target_ref,
            read_at: None,
            created_at: now,
        }))
    }

    /// Background EventBus observer bridging `approval.requested`, `notification.created` (written in atomic tx),
    /// and `task.progress_updated` (`WAITING_FOR_INPUT`) cleanly into WebSocket & external channels.
    pub fn spawn_event_bridge(&self, shutdown: tokio_util::sync::CancellationToken) {
        let svc = self.clone();
        tokio::spawn(async move {
            let mut rx = svc.events.subscribe();
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    ev = rx.recv() => {
                        match ev {
                            Ok(envelope) => {
                                svc.handle_domain_event(envelope).await;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    async fn handle_domain_event(&self, ev: EventEnvelope) {
        let prefs = self.get_preferences().await.unwrap_or_default();
        match ev.event_type.as_str() {
            "approval.requested" => {
                // `ApprovalService` already persisted the DB notification row atomically.
                // Emit `system.notification_created` for WS UI bell & forward to external channels per prefs.
                let approval_id = ev
                    .payload
                    .get("approval_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&ev.aggregate_id)
                    .to_string();
                let tool_name = ev
                    .payload
                    .get("tool_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool");
                let summary = ev
                    .payload
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Action requires human approval");
                let task_id = ev.payload.get("task_id").and_then(|v| v.as_str());
                let session_id = match task_id {
                    Some(tid) => self.lookup_task_session(tid).await,
                    None => None,
                };
                let title = self
                    .redactor
                    .redact_str(&format!("Approval required: {tool_name}"));
                let body = self.redactor.redact_str(summary);
                let alert = ChannelNotificationAlert {
                    notification_id: format!("ntf_{approval_id}"),
                    category: "approval".to_string(),
                    severity: "warning".to_string(),
                    title: title.clone(),
                    body: body.clone(),
                    target_ref: Some(approval_id.clone()),
                    session_id,
                };
                self.events.publish(EventEnvelope::new(
                    "system.notification_created",
                    "notify-svc",
                    SourceDomain::Infra,
                    approval_id.clone(),
                    ev.correlation_id,
                    Some(ev.event_id),
                    serde_json::json!({
                        "category": "approval",
                        "severity": "warning",
                        "title": title,
                        "body": body,
                        "target_ref": approval_id,
                        "action_url": derive_action_url("approval", Some(&approval_id)),
                    }),
                ));
                self.maybe_forward_alert(&prefs, alert);
            }
            "task.failed" => {
                let task_id = ev
                    .payload
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&ev.aggregate_id)
                    .to_string();
                let already_recorded: Option<String> = sqlx::query_scalar(
                    "SELECT id FROM notifications WHERE target_ref = ? AND category = 'task' LIMIT 1",
                )
                .bind(&task_id)
                .fetch_optional(self.db.read_pool())
                .await
                .ok()
                .flatten();
                if already_recorded.is_none() {
                    let msg = ev
                        .payload
                        .get("details")
                        .and_then(|d| d.get("message"))
                        .or_else(|| ev.payload.get("message"))
                        .or_else(|| ev.payload.get("error"))
                        .or_else(|| ev.payload.get("reason"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Task execution failed");
                    let session_id = self.lookup_task_session(&task_id).await;
                    let _ = self
                        .create_and_publish(CreateNotificationInput {
                            category: "task".to_string(),
                            severity: "error".to_string(),
                            title: "Task failed".to_string(),
                            body: msg.to_string(),
                            target_ref: Some(task_id),
                            correlation_id: ev.correlation_id,
                            session_id,
                        })
                        .await;
                }
            }
            "error.recorded" => {
                let sev = ev
                    .payload
                    .get("severity")
                    .and_then(|v| v.as_str())
                    .unwrap_or("error");
                if sev == "critical" && ev.payload.get("task_id").and_then(|v| v.as_str()).is_none()
                {
                    let err_id = ev
                        .payload
                        .get("error_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&ev.aggregate_id)
                        .to_string();
                    let code = ev
                        .payload
                        .get("error_code")
                        .and_then(|v| v.as_str())
                        .unwrap_or("SYSTEM_ERROR");
                    let msg = ev
                        .payload
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Critical system error recorded");
                    let _ = self
                        .create_and_publish(CreateNotificationInput {
                            category: "system".to_string(),
                            severity: "error".to_string(),
                            title: format!("System error ({code})"),
                            body: msg.to_string(),
                            target_ref: Some(err_id),
                            correlation_id: ev.correlation_id,
                            session_id: None,
                        })
                        .await;
                }
            }
            "notification.created" => {
                // Avoid infinite loop if emitted by `notify-svc` itself without channel alert yet:
                // Only forward `task_repo` / `automation` persisted notifications (`task` / `budget` / `system`).
                if ev.producer == "agent-runtime" {
                    let task_id = ev
                        .payload
                        .get("task_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    // Avoid duplicate `input` row if `engine.rs` already persisted it synchronously (`F-17`).
                    if let Some(ref tid) = task_id {
                        let existing_cnt: i64 = sqlx::query_scalar(
                            "SELECT COUNT(*) FROM notifications WHERE category = 'input' AND target_ref = ? AND read_at IS NULL",
                        )
                        .bind(tid)
                        .fetch_one(self.db.read_pool())
                        .await
                        .unwrap_or(0);
                        if existing_cnt > 0 {
                            return;
                        }
                    }
                    let question = ev
                        .payload
                        .get("question")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Agent requested input");
                    let session_id = match task_id.as_deref() {
                        Some(tid) => self.lookup_task_session(tid).await,
                        None => None,
                    };
                    let _ = self
                        .create_and_publish(CreateNotificationInput {
                            category: "input".to_string(),
                            severity: "warning".to_string(),
                            title: "Input requested by agent".to_string(),
                            body: question.to_string(),
                            target_ref: task_id,
                            correlation_id: ev.correlation_id,
                            session_id,
                        })
                        .await;
                    return;
                }
                if ev.producer == "notify-svc" && ev.aggregate_id.starts_with("ntf_") {
                    // Already handled if emitted by `create_and_publish`, EXCEPT rows inserted directly inside `task_repo.rs` / `automation`:
                    if ev.causation_id.is_some() {
                        let cat = ev
                            .payload
                            .get("category")
                            .and_then(|v| v.as_str())
                            .unwrap_or("task")
                            .to_string();
                        let sev = ev
                            .payload
                            .get("severity")
                            .and_then(|v| v.as_str())
                            .unwrap_or("info")
                            .to_string();
                        let title = self.redactor.redact_str(
                            ev.payload
                                .get("title")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Notification"),
                        );
                        let body = self.redactor.redact_str(
                            ev.payload
                                .get("body")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&title),
                        );
                        let target_ref = ev
                            .payload
                            .get("target_ref")
                            .and_then(|v| v.as_str())
                            .map(str::to_string);
                        let session_id = match target_ref.as_deref() {
                            Some(tid) if tid.starts_with("tsk_") => {
                                self.lookup_task_session(tid).await
                            }
                            _ => None,
                        };
                        self.maybe_forward_alert(
                            &prefs,
                            ChannelNotificationAlert {
                                notification_id: ev.aggregate_id,
                                category: cat,
                                severity: sev,
                                title,
                                body,
                                target_ref,
                                session_id,
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }

    async fn lookup_task_session(&self, task_id: &str) -> Option<String> {
        sqlx::query_scalar::<_, Option<String>>("SELECT session_id FROM tasks WHERE id = ?")
            .bind(task_id)
            .fetch_optional(self.db.read_pool())
            .await
            .ok()
            .flatten()
            .flatten()
    }

    fn maybe_forward_alert(
        &self,
        prefs: &NotificationPreferences,
        alert: ChannelNotificationAlert,
    ) {
        if !prefs.channel_forwarding_enabled {
            return;
        }
        if prefs.muted_categories.iter().any(|m| m == &alert.category) {
            return;
        }
        if !prefs.forward_categories.is_empty()
            && !prefs
                .forward_categories
                .iter()
                .any(|c| c == &alert.category)
        {
            return;
        }
        if severity_rank(&alert.severity) < severity_rank(&prefs.channel_min_severity) {
            return;
        }
        let _ = self.channel_alerts_tx.send(alert);
    }
}

fn should_persist_notification(
    prefs: &NotificationPreferences,
    category: &str,
    severity: &str,
) -> bool {
    if prefs.muted_categories.iter().any(|c| c == category) {
        return false;
    }
    if severity_rank(severity) < severity_rank(&prefs.min_severity) {
        return false;
    }
    if prefs.quiet_mode && severity == "info" && category != "approval" && category != "input" {
        return false;
    }
    true
}

fn severity_rank(sev: &str) -> u8 {
    match sev.trim().to_ascii_lowercase().as_str() {
        "error" => 3,
        "warning" => 2,
        _ => 1,
    }
}

fn normalize_severity(raw: &str) -> Result<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "info" => Ok("info"),
        "warning" => Ok("warning"),
        "error" => Ok("error"),
        _ => Err(CraftoriaError::validation(
            "INVALID_SEVERITY",
            format!("severity must be info, warning, or error (got '{raw}')"),
        )),
    }
}

fn normalize_category_opt(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "task" => Some("task"),
        "approval" => Some("approval"),
        "input" => Some("input"),
        "system" => Some("system"),
        "budget" => Some("budget"),
        _ => None,
    }
}

pub fn derive_action_url(category: &str, target_ref: Option<&str>) -> Option<String> {
    let target = target_ref?;
    Some(match category {
        "approval" => format!("/dashboard/security?approval={target}"),
        "input" => format!("/dashboard/chat?task={target}"),
        "task" => format!("/dashboard/tasks?task={target}"),
        "budget" => "/dashboard/observability".to_string(),
        _ => format!("/dashboard/observability?ref={target}"),
    })
}

fn row_to_notification(r: sqlx::sqlite::SqliteRow) -> NotificationRecord {
    let category: String = r.get("category");
    let target_ref: Option<String> = r.get("target_ref");
    NotificationRecord {
        action_url: derive_action_url(&category, target_ref.as_deref()),
        id: r.get("id"),
        category,
        severity: r.get("severity"),
        title: r.get("title"),
        body: r.get("body"),
        target_ref,
        read_at: r.get("read_at"),
        created_at: r.get("created_at"),
    }
}
