use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use sqlx::Row;
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use crate::agent::domain::AgentRepository;
use crate::agent::runtime::{
    AgentRuntimeEngine, PlanningMode, SteerAction, SubmitSessionMessageInput,
};
use crate::agent::session::{CreateSessionInput, SessionService};
use crate::api::rate_limit::GatewayRateLimiter;
use crate::channels::adapter::{
    ChannelAdapter, allowlist_matches, build_guarded_channel_client, send_channel_http_with_retry,
    validate_channel_url_syntax,
};
use crate::channels::discord::DiscordAdapter;
use crate::channels::models::{
    ChannelConfig, ChannelConnectionRecord, ChannelDeliveryReceipt, ChannelHealthReport,
    ChannelInboundMedia, ChannelMode, ChannelType, CreateChannelInput, InboundChannelMessage,
    OutboundChannelMessage, UpdateChannelInput, WebhookIngressContext, WebhookVerificationOutcome,
};
use crate::channels::notifications::{ChannelNotificationAlert, NotificationService};
use crate::channels::telegram::TelegramAdapter;
use crate::channels::whatsapp::WhatsappAdapter;
use crate::core::config::ChannelsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{MessageRole, SourceDomain, TaskStatus};
use crate::events::{EventBus, EventEnvelope};
use crate::security::approvals::{ApprovalDecision, ApprovalService};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::prompt_guard::{contains_suspicious_override, wrap_untrusted_content};
use crate::security::redaction::{SecretRedactor, SecretStore, register_env_ref_secret};
use crate::storage::{Database, insert_outbox_event};

/// Central manager for external messaging adapters (`H5`–`H7`), multi-channel session
/// routing (`H9`), notification forwarding (`H8`), and webhook/polling/gateway lifecycles.
#[derive(Clone)]
pub struct ChannelManager {
    db: Database,
    config: ChannelsConfig,
    secrets: Arc<dyn SecretStore>,
    redactor: SecretRedactor,
    audit: AuditLogger,
    events: EventBus,
    runtime: AgentRuntimeEngine,
    sessions: SessionService,
    agents: AgentRepository,
    approvals: ApprovalService,
    rate_limiter: GatewayRateLimiter,
    multimodal: Option<crate::multimodal::MultimodalService>,
    shutdown: CancellationToken,
    reconcile_notify: Arc<Notify>,
    worker_tokens: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

#[derive(Clone)]
pub struct ChannelManagerDeps {
    pub db: Database,
    pub config: ChannelsConfig,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub audit: AuditLogger,
    pub events: EventBus,
    pub runtime: AgentRuntimeEngine,
    pub sessions: SessionService,
    pub agents: AgentRepository,
    pub approvals: ApprovalService,
    pub rate_limiter: GatewayRateLimiter,
}

impl ChannelManager {
    pub fn new(deps: ChannelManagerDeps) -> Self {
        Self {
            db: deps.db,
            config: deps.config,
            secrets: deps.secrets,
            redactor: deps.redactor,
            audit: deps.audit,
            events: deps.events,
            runtime: deps.runtime,
            sessions: deps.sessions,
            agents: deps.agents,
            approvals: deps.approvals,
            rate_limiter: deps.rate_limiter,
            multimodal: None,
            shutdown: CancellationToken::new(),
            reconcile_notify: Arc::new(Notify::new()),
            worker_tokens: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_multimodal(mut self, multimodal: crate::multimodal::MultimodalService) -> Self {
        self.multimodal = Some(multimodal);
        self
    }

    pub fn shutdown(&self) {
        self.shutdown.cancel();
    }

    /// Spawn background async response delivery, `H8` alert forwarding, and polling/gateway runners.
    pub fn spawn_workers(&self, notifications: &NotificationService) {
        let mgr = self.clone();
        let cancel = self.shutdown.clone();
        tokio::spawn(async move {
            let mut rx = mgr.events.subscribe();
            let outbound_sem = Arc::new(tokio::sync::Semaphore::new(16));
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    ev = rx.recv() => {
                        match ev {
                            Ok(envelope) => {
                                if matches!(envelope.event_type.as_str(), "task.completed" | "task.failed") {
                                    // Offload HTTP outbound delivery so slow external APIs never block or lag the EventBus (`F-30`).
                                    let m = mgr.clone();
                                    let sem = outbound_sem.clone();
                                    tokio::spawn(async move {
                                        let Ok(_permit) = sem.acquire_owned().await else {
                                            return;
                                        };
                                        m.handle_task_terminal_event(&envelope).await;
                                    });
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });

        let mgr_alerts = self.clone();
        let cancel_alerts = self.shutdown.clone();
        let mut alert_rx = notifications.subscribe_channel_alerts();
        tokio::spawn(async move {
            let alert_sem = Arc::new(tokio::sync::Semaphore::new(16));
            loop {
                tokio::select! {
                    _ = cancel_alerts.cancelled() => break,
                    item = alert_rx.recv() => {
                        match item {
                            Ok(alert) => {
                                let m = mgr_alerts.clone();
                                let sem = alert_sem.clone();
                                tokio::spawn(async move {
                                    let Ok(_permit) = sem.acquire_owned().await else {
                                        return;
                                    };
                                    m.deliver_channel_alert(&alert).await;
                                });
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });

        let mgr_sup = self.clone();
        let cancel_sup = self.shutdown.clone();
        tokio::spawn(async move {
            mgr_sup.supervisor_loop(cancel_sup).await;
        });
        self.reconcile_notify.notify_one();
    }

    pub async fn list_channels(&self) -> Result<Vec<ChannelConnectionRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT c.id, c.channel_type, c.name, c.external_chat_id, c.session_id,
                   c.default_agent_id, c.secret_ref_id, sb.masked_preview AS bot_preview,
                   c.webhook_secret_ref_id, sw.masked_preview AS wh_preview,
                   c.allowlist_json, c.config_json, c.enabled, c.health_status,
                   c.last_error, c.last_activity_at, c.created_at, c.updated_at
            FROM channel_connections c
            LEFT JOIN secret_references sb ON sb.id = c.secret_ref_id
            LEFT JOIN secret_references sw ON sw.id = c.webhook_secret_ref_id
            ORDER BY c.created_at DESC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().filter_map(row_to_channel).collect())
    }

    pub async fn get_channel(&self, id: &str) -> Result<Option<ChannelConnectionRecord>> {
        let row = sqlx::query(
            r#"
            SELECT c.id, c.channel_type, c.name, c.external_chat_id, c.session_id,
                   c.default_agent_id, c.secret_ref_id, sb.masked_preview AS bot_preview,
                   c.webhook_secret_ref_id, sw.masked_preview AS wh_preview,
                   c.allowlist_json, c.config_json, c.enabled, c.health_status,
                   c.last_error, c.last_activity_at, c.created_at, c.updated_at
            FROM channel_connections c
            LEFT JOIN secret_references sb ON sb.id = c.secret_ref_id
            LEFT JOIN secret_references sw ON sw.id = c.webhook_secret_ref_id
            WHERE c.id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.and_then(row_to_channel))
    }

    pub async fn create_channel(
        &self,
        input: CreateChannelInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<ChannelConnectionRecord> {
        let chat_id = input.external_chat_id.trim().to_string();
        if chat_id.is_empty() {
            return Err(CraftoriaError::validation_field(
                "EMPTY_EXTERNAL_CHAT_ID",
                "external_chat_id",
                "external_chat_id cannot be empty",
                "external_chat_id cannot be empty",
            ));
        }

        let mut merged_allow = input.allowlist;
        merged_allow.extend(input.allowlist_json);
        let clean_allowlist = sanitize_allowlist(merged_allow)?;

        if let Some(sid) = &input.session_id {
            self.verify_session_exists(sid).await?;
        }
        if let Some(aid) = &input.default_agent_id {
            self.verify_agent_exists(aid).await?;
        }
        validate_channel_config_urls(&input.config)?;

        let id = format!("ch_{}", new_id());
        let bot_ref_id = self
            .store_optional_secret(
                &format!("channel:{id}:bot"),
                input.bot_token.as_deref(),
                input.bot_token_env_var.as_deref(),
            )
            .await?;
        let wh_ref_id = self
            .store_optional_secret(
                &format!("channel:{id}:webhook"),
                input.webhook_secret.as_deref(),
                input.webhook_secret_env_var.as_deref(),
            )
            .await?;

        let allow_json = serde_json::to_string(&clean_allowlist)
            .map_err(|e| CraftoriaError::Internal(format!("serialize allowlist: {e}")))?;
        let cfg_json = serde_json::to_string(&input.config)
            .map_err(|e| CraftoriaError::Internal(format!("serialize channel config: {e}")))?;
        let now = now_utc_iso();
        let enabled_i = if input.enabled { 1i64 } else { 0i64 };
        let clean_name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO channel_connections (
                id, channel_type, name, external_chat_id, session_id, default_agent_id,
                secret_ref_id, webhook_secret_ref_id, allowlist_json, config_json,
                enabled, health_status, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unknown', ?, ?)
            "#,
        )
        .bind(&id)
        .bind(input.channel_type.as_str())
        .bind(&clean_name)
        .bind(&chat_id)
        .bind(&input.session_id)
        .bind(&input.default_agent_id)
        .bind(&bot_ref_id)
        .bind(&wh_ref_id)
        .bind(&allow_json)
        .bind(&cfg_json)
        .bind(enabled_i)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "CHANNEL_CONFLICT",
                format!(
                    "channel '{}' for external_chat_id '{}' already exists",
                    input.channel_type.as_str(),
                    chat_id
                ),
            ));
        }
        res?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "channel.created".to_string(),
                    target_resource: format!("channel:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "channel_type": input.channel_type,
                        "external_chat_id": chat_id,
                        "session_id": input.session_id,
                        "allowlist_count": clean_allowlist.len(),
                        "enabled": input.enabled,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        let evt = EventEnvelope::new(
            "channel.updated",
            "channel-svc",
            SourceDomain::Infra,
            id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "channel_id": id,
                "channel_type": input.channel_type,
                "action": "created",
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        self.events.publish(evt);
        self.reconcile_notify.notify_one();

        self.get_channel(&id).await?.ok_or_else(|| {
            CraftoriaError::Internal("created channel disappeared unexpectedly".into())
        })
    }

    pub async fn update_channel(
        &self,
        id: &str,
        input: UpdateChannelInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<ChannelConnectionRecord> {
        let existing = self.get_channel(id).await?.ok_or_else(|| {
            CraftoriaError::not_found("CHANNEL_NOT_FOUND", format!("channel '{id}' not found"))
        })?;

        let next_name = match input.name {
            Some(opt) => opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            None => existing.name.clone(),
        };
        let next_session_id = match input.session_id {
            Some(opt) => {
                if let Some(sid) = &opt {
                    self.verify_session_exists(sid).await?;
                }
                opt
            }
            None => existing.session_id.clone(),
        };
        let next_agent_id = match input.default_agent_id {
            Some(opt) => {
                if let Some(aid) = &opt {
                    self.verify_agent_exists(aid).await?;
                }
                opt
            }
            None => existing.default_agent_id.clone(),
        };

        let merged_allow = match (input.allowlist, input.allowlist_json) {
            (Some(a), Some(b)) => {
                let mut m = a;
                m.extend(b);
                Some(m)
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let next_allow = match merged_allow {
            Some(list) => sanitize_allowlist(list)?,
            None => existing.allowlist.clone(),
        };
        let next_cfg = match input.config {
            Some(cfg) => {
                validate_channel_config_urls(&cfg)?;
                cfg
            }
            None => existing.config.clone(),
        };
        let next_enabled = input.enabled.unwrap_or(existing.enabled);

        let next_bot_ref = match self
            .store_optional_secret(
                &format!("channel:{id}:bot"),
                input.bot_token.as_deref(),
                input.bot_token_env_var.as_deref(),
            )
            .await?
        {
            Some(r) => Some(r),
            None => existing.secret_ref_id.clone(),
        };
        let next_wh_ref = match self
            .store_optional_secret(
                &format!("channel:{id}:webhook"),
                input.webhook_secret.as_deref(),
                input.webhook_secret_env_var.as_deref(),
            )
            .await?
        {
            Some(r) => Some(r),
            None => existing.webhook_secret_ref_id.clone(),
        };

        let allow_json = serde_json::to_string(&next_allow)
            .map_err(|e| CraftoriaError::Internal(format!("serialize allowlist: {e}")))?;
        let cfg_json = serde_json::to_string(&next_cfg)
            .map_err(|e| CraftoriaError::Internal(format!("serialize config: {e}")))?;
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE channel_connections
            SET name = ?, session_id = ?, default_agent_id = ?, secret_ref_id = ?,
                webhook_secret_ref_id = ?, allowlist_json = ?, config_json = ?,
                enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&next_name)
        .bind(&next_session_id)
        .bind(&next_agent_id)
        .bind(&next_bot_ref)
        .bind(&next_wh_ref)
        .bind(&allow_json)
        .bind(&cfg_json)
        .bind(if next_enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "channel.updated".to_string(),
                    target_resource: format!("channel:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "session_id": next_session_id,
                        "enabled": next_enabled,
                        "allowlist_count": next_allow.len(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.reconcile_notify.notify_one();
        self.get_channel(id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("CHANNEL_NOT_FOUND", "channel missing"))
    }

    pub async fn delete_channel(
        &self,
        id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query("DELETE FROM channel_connections WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Err(CraftoriaError::not_found(
                "CHANNEL_NOT_FOUND",
                format!("channel '{id}' not found"),
            ));
        }
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "channel.deleted".to_string(),
                    target_resource: format!("channel:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "channel_id": id }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;
        self.reconcile_notify.notify_one();
        Ok(())
    }

    /// Run live provider connectivity check via the channel adapter (`K8`, `H5`–`H7`).
    pub async fn test_channel(&self, id: &str) -> Result<ChannelHealthReport> {
        let conn = self.get_channel(id).await?.ok_or_else(|| {
            CraftoriaError::not_found("CHANNEL_NOT_FOUND", format!("channel '{id}' not found"))
        })?;
        let Some(ref sec_id) = conn.secret_ref_id else {
            return Ok(ChannelHealthReport {
                channel_id: conn.id,
                health_status: "disconnected".to_string(),
                detail: "no bot credential configured".to_string(),
            });
        };
        let bot_token = self.secrets.resolve_secret(sec_id).await?;
        let adapter = adapter_for(conn.channel_type);
        let report = adapter
            .probe_health(&conn, &bot_token, &self.config, &self.redactor)
            .await?;
        let err_opt = if report.health_status == "healthy" {
            None
        } else {
            Some(report.detail.as_str())
        };
        let _ = self
            .update_health_status(&conn.id, &report.health_status, err_opt)
            .await;
        Ok(report)
    }

    pub async fn send_explicit_message(
        &self,
        id: &str,
        text: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<ChannelDeliveryReceipt> {
        if text.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_MESSAGE",
                "outbound channel message text cannot be empty",
            ));
        }
        let conn = self.get_channel(id).await?.ok_or_else(|| {
            CraftoriaError::not_found("CHANNEL_NOT_FOUND", format!("channel '{id}' not found"))
        })?;
        let receipt = self
            .deliver_to_connection(
                &conn,
                &OutboundChannelMessage {
                    external_chat_id: conn.external_chat_id.clone(),
                    text: self.redactor.redact_str(text),
                    reply_to_message_id: None,
                },
            )
            .await?;

        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "channel.outbound_sent".to_string(),
                target_resource: format!("channel:{id}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({ "chunks": receipt.delivered_chunks }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;
        Ok(receipt)
    }

    /// Verify, rate-limit, allowlist, deduplicate, and route an inbound webhook for `channel_id` (`H5`–`H7`, `H9`).
    pub async fn handle_webhook_ingress(
        &self,
        expected_type: ChannelType,
        channel_id: &str,
        ctx: &WebhookIngressContext,
        correlation_id: &str,
    ) -> Result<ChannelIngressOutcome> {
        if ctx.body.len() > self.config.max_webhook_payload_bytes {
            return Err(CraftoriaError::PayloadTooLarge(format!(
                "channel webhook payload exceeds {} bytes",
                self.config.max_webhook_payload_bytes
            )));
        }

        let conn = self.get_channel(channel_id).await?.ok_or_else(|| {
            CraftoriaError::not_found(
                "CHANNEL_NOT_FOUND",
                format!("channel '{channel_id}' not found"),
            )
        })?;
        if conn.channel_type != expected_type {
            return Err(CraftoriaError::not_found(
                "CHANNEL_NOT_FOUND",
                format!("channel '{channel_id}' type mismatch"),
            ));
        }
        if !conn.enabled {
            return Err(CraftoriaError::forbidden(
                "CHANNEL_DISABLED",
                "channel connection is disabled",
            ));
        }

        let (allowed, _wait) = self
            .rate_limiter
            .allow(
                &format!("channel_ingress:{channel_id}"),
                self.config.webhook_rate_limit_per_min,
                self.config.webhook_rate_limit_burst,
            )
            .await;
        if !allowed {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "webhook".to_string(),
                    actor_id: Some(channel_id.to_string()),
                    action: "channel.rate_limited".to_string(),
                    target_resource: format!("channel:{channel_id}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({ "channel_type": expected_type }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::RateLimited(
                "channel webhook rate limit exceeded".into(),
            ));
        }

        let wh_secret = match &conn.webhook_secret_ref_id {
            Some(ref_id) => Some(self.secrets.resolve_secret(ref_id).await?),
            None => None,
        };

        let adapter = adapter_for(conn.channel_type);
        let verified = adapter
            .verify_and_parse_webhook(&conn, wh_secret.as_deref(), ctx)
            .await;

        let parsed_outcome = match verified {
            Ok(v) => v,
            Err(err) => {
                let _ = self
                    .audit
                    .record(AuditEntry {
                        actor_type: "webhook".to_string(),
                        actor_id: Some(channel_id.to_string()),
                        action: "channel.signature_rejected".to_string(),
                        target_resource: format!("channel:{channel_id}"),
                        outcome: "deny".to_string(),
                        metadata: serde_json::json!({
                            "channel_type": expected_type,
                            "error": err.client_message(),
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    })
                    .await;
                return Err(err);
            }
        };

        match parsed_outcome {
            WebhookVerificationOutcome::ChallengeResponse {
                status,
                content_type,
                body,
            } => Ok(ChannelIngressOutcome::Challenge {
                status,
                content_type,
                body,
            }),
            WebhookVerificationOutcome::Ignored => Ok(ChannelIngressOutcome::Processed {
                accepted: 0,
                rejected: 0,
                deduplicated: 0,
                task_ids: Vec::new(),
            }),
            WebhookVerificationOutcome::Messages(msgs) => {
                let mut accepted = 0usize;
                let mut rejected = 0usize;
                let mut deduplicated = 0usize;
                let mut task_ids = Vec::new();
                for msg in msgs {
                    match self
                        .process_verified_inbound(&conn, msg, correlation_id)
                        .await
                    {
                        Ok(InboundDispatch::Accepted(tid_opt)) => {
                            accepted += 1;
                            if let Some(tid) = tid_opt {
                                task_ids.push(tid);
                            }
                        }
                        Ok(InboundDispatch::RejectedAllowlist) => rejected += 1,
                        Ok(InboundDispatch::Deduplicated) => deduplicated += 1,
                        Err(e) => return Err(e),
                    }
                }
                Ok(ChannelIngressOutcome::Processed {
                    accepted,
                    rejected,
                    deduplicated,
                    task_ids,
                })
            }
        }
    }

    /// Process a cryptographically verified inbound message (from webhook, polling, or Gateway WS).
    pub async fn process_verified_inbound(
        &self,
        conn: &ChannelConnectionRecord,
        msg: InboundChannelMessage,
        correlation_id: &str,
    ) -> Result<InboundDispatch> {
        if !conn.enabled {
            return Ok(InboundDispatch::RejectedAllowlist);
        }

        // Strict sender allowlist check (`H5`-`H7` single-user boundary; NEVER trust shared channel IDs alone).
        let sender_ok = allowlist_matches(conn.channel_type, &conn.allowlist, &[&msg.sender_id]);
        let channel_scope_ok = if conn.config.allowed_guild_channel_ids.is_empty() {
            true
        } else {
            conn.config
                .allowed_guild_channel_ids
                .iter()
                .any(|c| c.trim() == msg.external_chat_id)
        };

        if !sender_ok || !channel_scope_ok {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "webhook".to_string(),
                    actor_id: Some(conn.id.clone()),
                    action: "channel.sender_rejected".to_string(),
                    target_resource: format!("channel:{}", conn.id),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "channel_type": conn.channel_type,
                        "sender_id": msg.sender_id,
                        "external_chat_id": msg.external_chat_id,
                        "reason": if !sender_ok { "sender_not_allowlisted" } else { "channel_not_allowlisted" },
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Ok(InboundDispatch::RejectedAllowlist);
        }

        // Deduplicate retries/replays by external message ID.
        if !self
            .try_mark_inbound_seen(&conn.id, &msg.external_message_id)
            .await?
        {
            return Ok(InboundDispatch::Deduplicated);
        }

        let _ = self.touch_activity(&conn.id).await;

        let trimmed = msg.text.trim();
        if trimmed.starts_with('/')
            && let Some(reply) = self
                .try_handle_channel_command(conn, &msg, trimmed, correlation_id)
                .await?
        {
            let _ = self
                .deliver_to_connection(
                    conn,
                    &OutboundChannelMessage {
                        external_chat_id: msg.external_chat_id.clone(),
                        text: reply,
                        reply_to_message_id: Some(msg.external_message_id.clone()),
                    },
                )
                .await;
            return Ok(InboundDispatch::Accepted(None));
        }

        // Ensure valid bound session (`H9` continuity).
        let session_id = match self
            .resolve_or_create_bound_session(conn, correlation_id)
            .await
        {
            Ok(Some(sid)) => sid,
            Ok(None) => {
                let _ = self
                    .deliver_to_connection(
                        conn,
                        &OutboundChannelMessage {
                            external_chat_id: msg.external_chat_id.clone(),
                            text: "No active session is bound to this channel. Use `/session <session_id>` or bind a default agent in the Control Dashboard."
                                .to_string(),
                            reply_to_message_id: Some(msg.external_message_id.clone()),
                        },
                    )
                    .await;
                return Ok(InboundDispatch::Accepted(None));
            }
            Err(e) => return Err(e),
        };

        // `I10` suspicious phrasing audit (content still routed safely as user input without escalating permissions).
        if contains_suspicious_override(trimmed) {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(msg.sender_id.clone()),
                    action: "channel.suspicious_prompt".to_string(),
                    target_resource: format!("session:{session_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "channel_type": conn.channel_type,
                        "channel_id": conn.id,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
        }

        // If bound session has a task waiting for clarification (`M3`), resume it directly (live or post-restart)!
        let waiting_db = self
            .runtime
            .tasks()
            .get_latest_session_task_by_statuses(&session_id, &[TaskStatus::WaitingForInput])
            .await?;
        if let Some(waiting_task) = waiting_db {
            self.runtime
                .steer_session(
                    &session_id,
                    SteerAction::Clarify,
                    Some(trimmed.to_string()),
                    correlation_id,
                )
                .await?;
            return Ok(InboundDispatch::Accepted(Some(waiting_task.id)));
        }

        // Process any inbound channel audio/image attachments (`J1`, `J4`, `J5`) via MultimodalService.
        let mut combined_text = trimmed.to_string();
        let mut forwarded_media: Vec<crate::providers::MediaAttachment> = Vec::new();
        if !msg.media_attachments.is_empty() {
            let mm =
                self.multimodal
                    .as_ref()
                    .ok_or_else(|| CraftoriaError::ProviderUnavailable {
                        code: "MULTIMODAL_UNAVAILABLE",
                        message: "multimodal service is not initialized for channel audio/media"
                            .into(),
                        retryable: false,
                    })?;
            for item in &msg.media_attachments {
                let src = match self.resolve_channel_media_source(conn, item).await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = self
                            .deliver_to_connection(
                                conn,
                                &OutboundChannelMessage {
                                    external_chat_id: msg.external_chat_id.clone(),
                                    text: format!(
                                        "Could not download attachment: {}",
                                        e.client_message()
                                    ),
                                    reply_to_message_id: Some(msg.external_message_id.clone()),
                                },
                            )
                            .await;
                        return Err(e);
                    }
                };
                if item.media_type == "audio" {
                    let stt_res = mm
                        .transcribe_audio(crate::multimodal::TranscribeAudioInput {
                            source: src,
                            language: None,
                            prompt: None,
                            explicit_model_id: None,
                            task_id: None,
                            session_id: Some(session_id.clone()),
                            agent_id: None,
                            workspace_id: None,
                            untrusted: true,
                            correlation_id: correlation_id.to_string(),
                        })
                        .await;
                    match stt_res {
                        Ok(out) => {
                            if !combined_text.is_empty() {
                                combined_text.push('\n');
                            }
                            combined_text.push_str(&format!(
                                "[Audio Transcript]\n{}",
                                out.untrusted_wrapped_text
                            ));
                        }
                        Err(e) => {
                            let _ = self
                                .deliver_to_connection(
                                    conn,
                                    &OutboundChannelMessage {
                                        external_chat_id: msg.external_chat_id.clone(),
                                        text: format!(
                                            "Audio transcription failed: {}",
                                            e.client_message()
                                        ),
                                        reply_to_message_id: Some(msg.external_message_id.clone()),
                                    },
                                )
                                .await;
                            return Err(e);
                        }
                    }
                } else if item.media_type == "image" {
                    let prepared = mm.prepare_image(src).await?;
                    forwarded_media.push(prepared.attachment);
                }
            }
        }

        // Submit turn into unified `A9`/`A10`/`A1` runtime, tagging external payload as untrusted (`I10`).
        let wrapped_text = wrap_untrusted_content(
            "channel",
            &format!("{}:{}", conn.channel_type.as_str(), msg.sender_id),
            &combined_text,
        );
        let clean_prompt = format!(
            "[Channel: {} | Sender: {}]\n{}",
            conn.channel_type.as_str(),
            msg.sender_id,
            wrapped_text
        );
        let (_msg_id, task) = self
            .runtime
            .submit_session_message(SubmitSessionMessageInput {
                session_id: session_id.clone(),
                content: clean_prompt,
                file_refs: Vec::new(),
                attachments: forwarded_media,
                explicit_model_id: None,
                planning_mode: PlanningMode::Auto,
                correlation_id: correlation_id.to_string(),
            })
            .await?;

        self.record_task_route(
            &task.id,
            &conn.id,
            conn.channel_type,
            &msg.external_chat_id,
            Some(&msg.external_message_id),
            &session_id,
        )
        .await?;

        Ok(InboundDispatch::Accepted(Some(task.id)))
    }

    async fn try_handle_channel_command(
        &self,
        conn: &ChannelConnectionRecord,
        msg: &InboundChannelMessage,
        cmd_text: &str,
        correlation_id: &str,
    ) -> Result<Option<String>> {
        let mut parts = cmd_text.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let rest = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "/sessions" => {
                // Scope `/sessions` strictly to sessions associated with this channel connection (`F-16`).
                let mut allowed_ids: Vec<String> = sqlx::query_scalar(
                    r#"
                    SELECT DISTINCT t.session_id
                    FROM channel_task_routes r
                    JOIN tasks t ON t.id = r.task_id
                    WHERE r.channel_connection_id = ? AND t.session_id IS NOT NULL
                    ORDER BY r.created_at DESC
                    LIMIT 10
                    "#,
                )
                .bind(&conn.id)
                .fetch_all(self.db.read_pool())
                .await
                .unwrap_or_default();
                if let Some(ref cur_sid) = conn.session_id
                    && !allowed_ids.contains(cur_sid)
                {
                    allowed_ids.insert(0, cur_sid.clone());
                }
                if allowed_ids.is_empty() {
                    return Ok(Some("No sessions found for this channel.".to_string()));
                }
                let mut lines = Vec::new();
                for sid in allowed_ids {
                    if let Ok(s) = self.sessions.get(&sid).await {
                        let marker = if conn.session_id.as_deref() == Some(s.id.as_str()) {
                            "*"
                        } else {
                            "-"
                        };
                        lines.push(format!(
                            "{marker} {} ({})",
                            s.id,
                            s.title.as_deref().unwrap_or("Untitled")
                        ));
                    }
                }
                if lines.is_empty() {
                    return Ok(Some("No sessions found for this channel.".to_string()));
                }
                Ok(Some(format!("Sessions:\n{}", lines.join("\n"))))
            }
            "/session" => {
                if rest.is_empty() {
                    return Ok(Some(format!(
                        "Active session: {}",
                        conn.session_id.as_deref().unwrap_or("(none)")
                    )));
                }
                let is_bound_to_channel = conn.session_id.as_deref() == Some(rest)
                    || sqlx::query_scalar::<_, i64>(
                        r#"
                        SELECT COUNT(*)
                        FROM channel_task_routes r
                        JOIN tasks t ON t.id = r.task_id
                        WHERE r.channel_connection_id = ? AND t.session_id = ?
                        "#,
                    )
                    .bind(&conn.id)
                    .bind(rest)
                    .fetch_one(self.db.read_pool())
                    .await
                    .unwrap_or(0)
                        > 0;
                if !is_bound_to_channel {
                    return Ok(Some(format!(
                        "Session '{rest}' is not authorized for this channel."
                    )));
                }
                if self.sessions.get(rest).await.is_err() {
                    return Ok(Some(format!("Session '{rest}' not found.")));
                }
                self.set_connection_session(&conn.id, Some(rest)).await?;
                Ok(Some(format!("Switched active session to {rest}.")))
            }
            "/new" => {
                let Some(agent_id) = &conn.default_agent_id else {
                    return Ok(Some(
                        "Cannot create session: no default_agent_id configured on this channel."
                            .to_string(),
                    ));
                };
                let title = if rest.is_empty() {
                    Some(format!("{} Chat", conn.channel_type.as_str()))
                } else {
                    Some(rest.to_string())
                };
                let sess = self
                    .sessions
                    .create(
                        CreateSessionInput {
                            agent_id: agent_id.clone(),
                            workspace_id: None,
                            title,
                        },
                        correlation_id,
                    )
                    .await?;
                self.set_connection_session(&conn.id, Some(&sess.id))
                    .await?;
                Ok(Some(format!("Started and bound new session {}.", sess.id)))
            }
            "/status" => {
                let Some(sid) = &conn.session_id else {
                    return Ok(Some("No active session bound.".to_string()));
                };
                let row = sqlx::query(
                    "SELECT id, status, result_summary FROM tasks WHERE session_id = ? ORDER BY created_at DESC LIMIT 1",
                )
                .bind(sid)
                .fetch_optional(self.db.read_pool())
                .await?;
                match row {
                    Some(r) => {
                        let tid: String = r.get("id");
                        let st: String = r.get("status");
                        let sum: Option<String> = r.get("result_summary");
                        Ok(Some(format!(
                            "Session {sid}: latest task {tid} [{st}]{}",
                            sum.map(|s| format!("\n{s}")).unwrap_or_default()
                        )))
                    }
                    None => Ok(Some(format!("Session {sid}: no tasks executed yet."))),
                }
            }
            "/cancel" => {
                let Some(sid) = &conn.session_id else {
                    return Ok(Some("No active session bound.".to_string()));
                };
                match self
                    .runtime
                    .steer_session(sid, SteerAction::Cancel, None, correlation_id)
                    .await
                {
                    Ok(t) => Ok(Some(format!("Cancelled task {}.", t.id))),
                    Err(e) => Ok(Some(format!("Cancel skipped: {}", e.client_message()))),
                }
            }
            "/approve" | "/deny" => {
                let mut tokens = rest.splitn(2, char::is_whitespace);
                let apr_id = tokens.next().unwrap_or("").trim();
                let note = tokens.next().map(str::trim).filter(|s| !s.is_empty());
                if apr_id.is_empty() {
                    return Ok(Some(format!("Usage: {cmd} <approval_id> [note]")));
                }
                let decision = if cmd == "/approve" {
                    ApprovalDecision::Approved
                } else {
                    ApprovalDecision::Denied
                };
                // Enforce channel ownership of the approval's originating task/session (`F-16`).
                let approval_task_id: Option<String> =
                    sqlx::query_scalar("SELECT task_id FROM approvals WHERE id = ?")
                        .bind(apr_id)
                        .fetch_optional(self.db.read_pool())
                        .await
                        .ok()
                        .flatten();
                let authorized_for_channel = if let Some(ref tid) = approval_task_id {
                    let via_route = sqlx::query_scalar::<_, i64>(
                        "SELECT COUNT(*) FROM channel_task_routes WHERE channel_connection_id = ? AND task_id = ?",
                    )
                    .bind(&conn.id)
                    .bind(tid)
                    .fetch_one(self.db.read_pool())
                    .await
                    .unwrap_or(0)
                        > 0;
                    let via_session = if let Some(ref sid) = conn.session_id {
                        sqlx::query_scalar::<_, i64>(
                            "SELECT COUNT(*) FROM tasks WHERE id = ? AND session_id = ?",
                        )
                        .bind(tid)
                        .bind(sid)
                        .fetch_one(self.db.read_pool())
                        .await
                        .unwrap_or(0)
                            > 0
                    } else {
                        false
                    };
                    via_route || via_session
                } else {
                    false
                };
                if !authorized_for_channel {
                    return Ok(Some(format!(
                        "Approval '{apr_id}' is not associated with this channel."
                    )));
                }
                match self
                    .approvals
                    .decide(
                        apr_id,
                        decision,
                        note,
                        &format!("{}:{}", conn.channel_type.as_str(), msg.sender_id),
                        correlation_id,
                    )
                    .await
                {
                    Ok(rec) => {
                        if rec.action_type == "tool_call" {
                            let _ = self
                                .runtime
                                .resume_post_restart_decided_task(
                                    &rec.task_id,
                                    &rec.status,
                                    correlation_id,
                                )
                                .await;
                        }
                        Ok(Some(format!("Approval {} marked {}.", rec.id, rec.status)))
                    }
                    Err(e) => Ok(Some(format!("Approval failed: {}", e.client_message()))),
                }
            }
            _ => Ok(None),
        }
    }

    async fn resolve_or_create_bound_session(
        &self,
        conn: &ChannelConnectionRecord,
        correlation_id: &str,
    ) -> Result<Option<String>> {
        if let Some(sid) = &conn.session_id
            && self.sessions.get(sid).await.is_ok()
        {
            return Ok(Some(sid.clone()));
        }
        let Some(agent_id) = &conn.default_agent_id else {
            return Ok(None);
        };
        let sess = self
            .sessions
            .create(
                CreateSessionInput {
                    agent_id: agent_id.clone(),
                    workspace_id: None,
                    title: Some(format!(
                        "{} ({})",
                        conn.name.as_deref().unwrap_or(conn.channel_type.as_str()),
                        conn.external_chat_id
                    )),
                },
                correlation_id,
            )
            .await?;
        self.set_connection_session(&conn.id, Some(&sess.id))
            .await?;
        Ok(Some(sess.id))
    }

    async fn handle_task_terminal_event(&self, ev: &EventEnvelope) {
        let task_id = ev
            .payload
            .get("task_id")
            .and_then(|v| v.as_str())
            .unwrap_or(&ev.aggregate_id);

        let mut route_row = sqlx::query(
            r#"
            SELECT task_id, channel_connection_id, external_chat_id, reply_to_message_id, session_id
            FROM channel_task_routes
            WHERE task_id = ? AND delivered_at IS NULL
            "#,
        )
        .bind(task_id)
        .fetch_optional(self.db.read_pool())
        .await
        .ok()
        .flatten();

        // Guard against a fast-completing task racing ahead of `record_task_route` commit (`F-21`).
        if route_row.is_none() {
            tokio::time::sleep(Duration::from_millis(30)).await;
            route_row = sqlx::query(
                r#"
                SELECT task_id, channel_connection_id, external_chat_id, reply_to_message_id, session_id
                FROM channel_task_routes
                WHERE task_id = ? AND delivered_at IS NULL
                "#,
            )
            .bind(task_id)
            .fetch_optional(self.db.read_pool())
            .await
            .ok()
            .flatten();
        }

        let Some(row) = route_row else {
            return;
        };
        let channel_id: String = row.get("channel_connection_id");
        let ext_chat_id: String = row.get("external_chat_id");
        let reply_to: Option<String> = row.get("reply_to_message_id");
        let session_id: Option<String> = row.get("session_id");

        let Ok(Some(conn)) = self.get_channel(&channel_id).await else {
            return;
        };
        if !conn.enabled {
            return;
        }

        let text = if ev.event_type == "task.completed" {
            self.load_task_reply_text(task_id, session_id.as_deref())
                .await
                .unwrap_or_else(|| "Task completed.".to_string())
        } else {
            let err_msg = ev
                .payload
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("Task failed.");
            format!("Task failed: {}", self.redactor.redact_str(err_msg))
        };

        let res = self
            .deliver_to_connection(
                &conn,
                &OutboundChannelMessage {
                    external_chat_id: ext_chat_id,
                    text: self.redactor.redact_str(&text),
                    reply_to_message_id: reply_to,
                },
            )
            .await;

        let now = now_utc_iso();
        if let Ok(mut tx) = self.db.begin_write().await {
            match res {
                Ok(_) => {
                    let _ = sqlx::query(
                        "UPDATE channel_task_routes SET delivered_at = ?, delivery_error = NULL WHERE task_id = ?",
                    )
                    .bind(&now)
                    .bind(task_id)
                    .execute(&mut *tx)
                    .await;
                }
                Err(err) => {
                    let err_msg = self.redactor.redact_str(&err.client_message());
                    warn!(channel_id = %channel_id, task_id = %task_id, error = %err_msg, "failed delivering task reply to channel");
                    let _ = sqlx::query(
                        "UPDATE channel_task_routes SET delivery_error = ? WHERE task_id = ?",
                    )
                    .bind(&err_msg)
                    .bind(task_id)
                    .execute(&mut *tx)
                    .await;
                }
            }
            let _ = tx.commit().await;
        }
    }

    async fn load_task_reply_text(
        &self,
        task_id: &str,
        session_id: Option<&str>,
    ) -> Option<String> {
        if let Some(sid) = session_id
            && let Ok(Some(content)) = sqlx::query_scalar::<_, String>(
                "SELECT content_redacted FROM messages WHERE session_id = ? AND task_id = ? AND role = ? ORDER BY seq_no DESC LIMIT 1",
            )
            .bind(sid)
            .bind(task_id)
            .bind(MessageRole::Assistant.as_str())
            .fetch_optional(self.db.read_pool())
            .await
        {
            return Some(content);
        }
        sqlx::query_scalar::<_, Option<String>>("SELECT result_summary FROM tasks WHERE id = ?")
            .bind(task_id)
            .fetch_optional(self.db.read_pool())
            .await
            .ok()
            .flatten()
            .flatten()
    }

    async fn deliver_channel_alert(&self, alert: &ChannelNotificationAlert) {
        let Ok(channels) = self.list_channels().await else {
            return;
        };
        let formatted = match (&alert.category[..], &alert.target_ref) {
            ("approval", Some(apr_id)) => format!(
                "[{} | {}]\n{}\nReply `/approve {}` or `/deny {}`",
                alert.severity.to_ascii_uppercase(),
                alert.title,
                alert.body,
                apr_id,
                apr_id
            ),
            _ => format!(
                "[{} | {}]\n{}",
                alert.severity.to_ascii_uppercase(),
                alert.title,
                alert.body
            ),
        };
        let safe_text = self.redactor.redact_str(&formatted);

        for conn in channels {
            if !conn.enabled || conn.secret_ref_id.is_none() {
                continue;
            }
            if let Some(alert_sid) = &alert.session_id
                && let Some(bound_sid) = &conn.session_id
                && alert_sid != bound_sid
            {
                continue;
            }
            let _ = self
                .deliver_to_connection(
                    &conn,
                    &OutboundChannelMessage {
                        external_chat_id: conn.external_chat_id.clone(),
                        text: safe_text.clone(),
                        reply_to_message_id: None,
                    },
                )
                .await;
        }
    }

    pub async fn deliver_to_connection(
        &self,
        conn: &ChannelConnectionRecord,
        msg: &OutboundChannelMessage,
    ) -> Result<ChannelDeliveryReceipt> {
        let sec_id = conn.secret_ref_id.as_deref().ok_or_else(|| {
            CraftoriaError::validation(
                "CHANNEL_CREDENTIAL_MISSING",
                format!("channel '{}' has no bot token configured", conn.id),
            )
        })?;
        let bot_token = self.secrets.resolve_secret(sec_id).await?;
        let adapter = adapter_for(conn.channel_type);
        let res = adapter
            .send_message(conn, &bot_token, msg, &self.config, &self.redactor)
            .await;

        match &res {
            Ok(_) => {
                let _ = self.update_health_status(&conn.id, "healthy", None).await;
            }
            Err(e) => {
                let err_msg = self.redactor.redact_str(&e.client_message());
                let _ = self
                    .update_health_status(&conn.id, "degraded", Some(&err_msg))
                    .await;
            }
        }
        res
    }

    async fn supervisor_loop(&self, cancel: CancellationToken) {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            self.reconcile_background_workers().await;
            tokio::select! {
                _ = cancel.cancelled() => {
                    let mut guard = self.worker_tokens.lock().await;
                    for (_, tok) in guard.drain() {
                        tok.cancel();
                    }
                    break;
                }
                _ = self.reconcile_notify.notified() => {}
                _ = tick.tick() => {}
            }
        }
    }

    async fn reconcile_background_workers(&self) {
        let Ok(channels) = self.list_channels().await else {
            return;
        };
        let mut desired: HashMap<String, ChannelConnectionRecord> = HashMap::new();
        for ch in channels {
            if !ch.enabled || ch.secret_ref_id.is_none() {
                continue;
            }
            let wants_worker = matches!(
                (ch.channel_type, ch.config.mode),
                (ChannelType::Telegram, ChannelMode::Polling)
                    | (ChannelType::Discord, ChannelMode::Gateway)
            );
            if wants_worker {
                desired.insert(ch.id.clone(), ch);
            }
        }

        let mut guard = self.worker_tokens.lock().await;
        let stale: Vec<String> = guard
            .keys()
            .filter(|id| !desired.contains_key(*id))
            .cloned()
            .collect();
        for id in stale {
            if let Some(tok) = guard.remove(&id) {
                tok.cancel();
            }
        }

        for (id, conn) in desired {
            if guard.contains_key(&id) {
                continue;
            }
            let child_tok = self.shutdown.child_token();
            guard.insert(id.clone(), child_tok.clone());
            let mgr = self.clone();
            let id_for_cleanup = id.clone();
            tokio::spawn(async move {
                mgr.run_channel_worker(conn, child_tok).await;
                // Remove exited worker token so supervisor can respawn if still enabled (`F-21`).
                mgr.worker_tokens.lock().await.remove(&id_for_cleanup);
            });
        }
    }

    async fn run_channel_worker(&self, conn: ChannelConnectionRecord, cancel: CancellationToken) {
        let mut backoff_ms: u64 = self.config.polling_interval_ms.max(200);
        let mut tg_offset: Option<i64> = None;

        loop {
            if cancel.is_cancelled() {
                break;
            }
            let Ok(Some(fresh_conn)) = self.get_channel(&conn.id).await else {
                break;
            };
            if !fresh_conn.enabled {
                break;
            }
            let Some(ref sec_id) = fresh_conn.secret_ref_id else {
                break;
            };
            let Ok(bot_token) = self.secrets.resolve_secret(sec_id).await else {
                let _ = self
                    .update_health_status(
                        &fresh_conn.id,
                        "disconnected",
                        Some("channel bot token missing from secret store"),
                    )
                    .await;
                break;
            };

            match (fresh_conn.channel_type, fresh_conn.config.mode) {
                (ChannelType::Telegram, ChannelMode::Polling) => {
                    let tg = TelegramAdapter;
                    match tg
                        .poll_updates(
                            &fresh_conn,
                            &bot_token,
                            tg_offset,
                            &self.config,
                            &self.redactor,
                        )
                        .await
                    {
                        Ok((max_id, msgs)) => {
                            if let Some(uid) = max_id {
                                tg_offset = Some(uid + 1);
                            }
                            let _ = self
                                .update_health_status(&fresh_conn.id, "healthy", None)
                                .await;
                            backoff_ms = self.config.polling_interval_ms.max(200);
                            for m in msgs {
                                let corr = format!("cor_{}", new_id());
                                let _ = self.process_verified_inbound(&fresh_conn, m, &corr).await;
                            }
                            tokio::select! {
                                _ = cancel.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                            }
                        }
                        Err(e) => {
                            let msg = self.redactor.redact_str(&e.client_message());
                            let _ = self
                                .update_health_status(&fresh_conn.id, "degraded", Some(&msg))
                                .await;
                            tokio::select! {
                                _ = cancel.cancelled() => break,
                                _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                            }
                            backoff_ms = (backoff_ms * 2).min(30_000);
                        }
                    }
                }
                (ChannelType::Discord, ChannelMode::Gateway) => {
                    let discord = DiscordAdapter;
                    let mgr_cb = self.clone();
                    let conn_cb = fresh_conn.clone();
                    let res = discord
                        .run_gateway_once(
                            &fresh_conn,
                            &bot_token,
                            &self.config,
                            cancel.clone(),
                            move |msg| {
                                let mgr = mgr_cb.clone();
                                let c = conn_cb.clone();
                                async move {
                                    let corr = format!("cor_{}", new_id());
                                    let _ = mgr.process_verified_inbound(&c, msg, &corr).await;
                                }
                            },
                        )
                        .await;
                    if cancel.is_cancelled() {
                        break;
                    }
                    if let Err(e) = res {
                        let msg = self.redactor.redact_str(&e.client_message());
                        let _ = self
                            .update_health_status(&fresh_conn.id, "degraded", Some(&msg))
                            .await;
                    }
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                    }
                    backoff_ms = (backoff_ms * 2).min(30_000);
                }
                _ => break,
            }
        }
    }

    async fn store_optional_secret(
        &self,
        name: &str,
        raw_secret: Option<&str>,
        env_var: Option<&str>,
    ) -> Result<Option<String>> {
        if let Some(raw) = raw_secret.map(str::trim).filter(|s| !s.is_empty()) {
            let rec = self.secrets.put_secret(name, raw).await?;
            return Ok(Some(rec.id));
        }
        if let Some(ev) = env_var.map(str::trim).filter(|s| !s.is_empty()) {
            let rec = register_env_ref_secret(&self.db, &self.redactor, name, ev).await?;
            return Ok(Some(rec.id));
        }
        Ok(None)
    }

    async fn try_mark_inbound_seen(&self, channel_id: &str, ext_id: &str) -> Result<bool> {
        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            "INSERT OR IGNORE INTO channel_inbound_dedup (channel_connection_id, external_event_id) VALUES (?, ?)",
        )
        .bind(channel_id)
        .bind(ext_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    async fn record_task_route(
        &self,
        task_id: &str,
        channel_id: &str,
        channel_type: ChannelType,
        external_chat_id: &str,
        reply_to: Option<&str>,
        session_id: &str,
    ) -> Result<()> {
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO channel_task_routes (
                task_id, channel_connection_id, channel_type, external_chat_id,
                reply_to_message_id, session_id
            ) VALUES (?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(task_id)
        .bind(channel_id)
        .bind(channel_type.as_str())
        .bind(external_chat_id)
        .bind(reply_to)
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn set_connection_session(
        &self,
        channel_id: &str,
        session_id: Option<&str>,
    ) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE channel_connections SET session_id = ?, updated_at = ? WHERE id = ?")
            .bind(session_id)
            .bind(&now)
            .bind(channel_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn touch_activity(&self, channel_id: &str) -> Result<()> {
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE channel_connections SET last_activity_at = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(&now)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn update_health_status(
        &self,
        channel_id: &str,
        status: &str,
        last_error: Option<&str>,
    ) -> Result<()> {
        let now = now_utc_iso();
        let scrubbed_err = last_error.map(|e| self.redactor.redact_str(e));
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE channel_connections SET health_status = ?, last_error = ?, updated_at = ? WHERE id = ?",
        )
        .bind(status)
        .bind(&scrubbed_err)
        .bind(&now)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn verify_session_exists(&self, session_id: &str) -> Result<()> {
        let _ = self.sessions.get(session_id).await?;
        Ok(())
    }

    async fn resolve_channel_media_source(
        &self,
        conn: &ChannelConnectionRecord,
        item: &ChannelInboundMedia,
    ) -> Result<crate::multimodal::MediaSource> {
        if !item.data_or_url.trim().is_empty() {
            return Ok(crate::multimodal::MediaSource::Inline {
                data_or_url: item.data_or_url.clone(),
                mime_type: item.mime_type.clone(),
                filename: item.filename.clone(),
                duration_secs: item.duration_secs,
            });
        }

        let sec_id =
            conn.secret_ref_id
                .as_deref()
                .ok_or_else(|| CraftoriaError::ProviderUnavailable {
                    code: "CHANNEL_SECRET_MISSING",
                    message: "channel bot token is required to fetch media attachment".into(),
                    retryable: false,
                })?;
        let bot_token = self.secrets.resolve_secret(sec_id).await?;
        let timeout = Duration::from_secs(self.config.http_timeout_secs);

        if let Some(tg_file_id) = &item.telegram_file_id {
            if !is_safe_channel_url_token(tg_file_id) {
                return Err(CraftoriaError::validation(
                    "INVALID_CHANNEL_MEDIA_ID",
                    "telegram file_id contains unsafe URL characters",
                ));
            }
            let base = conn
                .config
                .api_base_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&self.config.telegram_api_base_url)
                .trim_end_matches('/');
            let client =
                build_guarded_channel_client(base, self.config.allow_private_endpoints, timeout)
                    .await?;
            let meta_url = format!("{base}/bot{bot_token}/getFile?file_id={tg_file_id}");
            let (st, meta_body) = send_channel_http_with_retry(
                &client,
                reqwest::Method::GET,
                &meta_url,
                None,
                None,
                &self.redactor,
            )
            .await?;
            if !(200..300).contains(&st) {
                return Err(CraftoriaError::bad_request(
                    "CHANNEL_MEDIA_FETCH_FAILED",
                    format!("telegram getFile returned HTTP {st}"),
                ));
            }
            let parsed: serde_json::Value = serde_json::from_str(&meta_body).unwrap_or_default();
            let file_path = parsed
                .get("result")
                .and_then(|r| r.get("file_path"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    CraftoriaError::bad_request(
                        "CHANNEL_MEDIA_FETCH_FAILED",
                        "telegram getFile response missing file_path",
                    )
                })?;
            if file_path.contains("..") || file_path.contains('?') || file_path.contains('#') {
                return Err(CraftoriaError::validation(
                    "INVALID_CHANNEL_MEDIA_ID",
                    "telegram file_path contains unsafe path characters",
                ));
            }
            let dl_url = format!(
                "{base}/file/bot{bot_token}/{}",
                file_path.trim_start_matches('/')
            );
            let dl_resp = client.get(&dl_url).send().await.map_err(|e| {
                CraftoriaError::ProviderUnavailable {
                    code: "CHANNEL_MEDIA_FETCH_FAILED",
                    message: format!("failed fetching telegram file: {e}"),
                    retryable: true,
                }
            })?;
            let bytes = read_capped_media_bytes(dl_resp, 25 * 1024 * 1024).await?;
            return Ok(crate::multimodal::MediaSource::RawBytes {
                bytes,
                mime_type: item.mime_type.clone(),
                filename: item
                    .filename
                    .clone()
                    .or_else(|| Some(file_path.to_string())),
                duration_secs: item.duration_secs,
            });
        }

        if let Some(wa_media_id) = &item.whatsapp_media_id {
            if !is_safe_channel_url_token(wa_media_id) {
                return Err(CraftoriaError::validation(
                    "INVALID_CHANNEL_MEDIA_ID",
                    "whatsapp media_id contains unsafe URL characters",
                ));
            }
            let base = conn
                .config
                .api_base_url
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&self.config.whatsapp_api_base_url)
                .trim_end_matches('/');
            let client =
                build_guarded_channel_client(base, self.config.allow_private_endpoints, timeout)
                    .await?;
            let meta_url = format!("{base}/{wa_media_id}");
            let (st, meta_body) = send_channel_http_with_retry(
                &client,
                reqwest::Method::GET,
                &meta_url,
                Some(("Bearer", &bot_token)),
                None,
                &self.redactor,
            )
            .await?;
            if !(200..300).contains(&st) {
                return Err(CraftoriaError::bad_request(
                    "CHANNEL_MEDIA_FETCH_FAILED",
                    format!("whatsapp media lookup returned HTTP {st}"),
                ));
            }
            let parsed: serde_json::Value = serde_json::from_str(&meta_body).unwrap_or_default();
            let dl_url = parsed.get("url").and_then(|v| v.as_str()).ok_or_else(|| {
                CraftoriaError::bad_request(
                    "CHANNEL_MEDIA_FETCH_FAILED",
                    "whatsapp media metadata missing download url",
                )
            })?;
            let dl_client =
                build_guarded_channel_client(dl_url, self.config.allow_private_endpoints, timeout)
                    .await?;
            let dl_resp = dl_client
                .get(dl_url)
                .bearer_auth(&bot_token)
                .send()
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "CHANNEL_MEDIA_FETCH_FAILED",
                    message: format!("failed fetching whatsapp media bytes: {e}"),
                    retryable: true,
                })?;
            let bytes = read_capped_media_bytes(dl_resp, 25 * 1024 * 1024).await?;
            return Ok(crate::multimodal::MediaSource::RawBytes {
                bytes,
                mime_type: item.mime_type.clone(),
                filename: item.filename.clone(),
                duration_secs: item.duration_secs,
            });
        }

        Err(CraftoriaError::bad_request(
            "INVALID_ATTACHMENT",
            "channel media attachment missing data_or_url or media identifier",
        ))
    }

    async fn verify_agent_exists(&self, agent_id: &str) -> Result<()> {
        if self.agents.get_agent(agent_id).await?.is_none() {
            return Err(CraftoriaError::validation(
                "AGENT_NOT_FOUND",
                format!("agent '{agent_id}' not found"),
            ));
        }
        Ok(())
    }
}

pub enum InboundDispatch {
    Accepted(Option<String>),
    RejectedAllowlist,
    Deduplicated,
}

fn is_safe_channel_url_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !s.contains("..")
}

async fn read_capped_media_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "channel media attachment ({len} bytes) exceeds {max_bytes}-byte limit"
        )));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| CraftoriaError::ProviderUnavailable {
            code: "CHANNEL_MEDIA_FETCH_FAILED",
            message: format!("failed streaming channel media bytes: {e}"),
            retryable: true,
        })?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(CraftoriaError::PayloadTooLarge(format!(
                "channel media attachment exceeds {max_bytes}-byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub enum ChannelIngressOutcome {
    Challenge {
        status: u16,
        content_type: &'static str,
        body: String,
    },
    Processed {
        accepted: usize,
        rejected: usize,
        deduplicated: usize,
        task_ids: Vec<String>,
    },
}

fn adapter_for(kind: ChannelType) -> Box<dyn ChannelAdapter> {
    match kind {
        ChannelType::Telegram => Box::new(TelegramAdapter),
        ChannelType::Discord => Box::new(DiscordAdapter),
        ChannelType::Whatsapp => Box::new(WhatsappAdapter),
    }
}

fn sanitize_allowlist(items: Vec<String>) -> Result<Vec<String>> {
    let mut clean = Vec::new();
    for raw in items {
        let s = raw.trim();
        if !s.is_empty() && !clean.iter().any(|existing| existing == s) {
            clean.push(s.to_string());
        }
    }
    if clean.is_empty() {
        return Err(CraftoriaError::validation_field(
            "EMPTY_ALLOWLIST",
            "allowlist",
            "channel allowlist cannot be empty",
            "channel allowlist must contain at least one authorized sender identifier",
        ));
    }
    Ok(clean)
}

fn validate_channel_config_urls(cfg: &ChannelConfig) -> Result<()> {
    if let Some(base) = cfg
        .api_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_channel_url_syntax(base, false)?;
    }
    if let Some(gw) = cfg
        .gateway_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_channel_url_syntax(gw, true)?;
    }
    Ok(())
}

fn row_to_channel(r: sqlx::sqlite::SqliteRow) -> Option<ChannelConnectionRecord> {
    let type_str: String = r.get("channel_type");
    let channel_type = ChannelType::from_db(&type_str)?;
    let allow_str: String = r.get("allowlist_json");
    let cfg_str: String = r.get("config_json");
    let allowlist = serde_json::from_str::<Vec<String>>(&allow_str).unwrap_or_default();
    let config = serde_json::from_str::<ChannelConfig>(&cfg_str).unwrap_or_default();
    let created_at: String = r.get("created_at");
    let updated_at: Option<String> = r.get("updated_at");

    Some(ChannelConnectionRecord {
        id: r.get("id"),
        channel_type,
        name: r.get("name"),
        external_chat_id: r.get("external_chat_id"),
        session_id: r.get("session_id"),
        default_agent_id: r.get("default_agent_id"),
        secret_ref_id: r.get("secret_ref_id"),
        masked_secret_preview: r.get("bot_preview"),
        webhook_secret_ref_id: r.get("webhook_secret_ref_id"),
        masked_webhook_secret_preview: r.get("wh_preview"),
        allowlist,
        config,
        enabled: r.get::<i64, _>("enabled") == 1,
        health_status: r.get("health_status"),
        last_error: r.get("last_error"),
        last_activity_at: r.get("last_activity_at"),
        updated_at: updated_at.unwrap_or_else(|| created_at.clone()),
        created_at,
    })
}
