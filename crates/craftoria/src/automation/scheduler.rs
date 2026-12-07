use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use tokio::sync::Mutex;
use tracing::{debug, error, info, warn};

use crate::agent::runtime::task_repo::CreateTaskRowInput;
use crate::agent::runtime::{AgentRuntimeEngine, PlanningMode, TaskOrigin};
use crate::agent::{AgentRepository, WorkflowService};
use crate::automation::cron::{CronSchedule, ScheduleTimezone};
use crate::automation::models::{
    CreateScheduledJobInput, HeartbeatStatus, HeartbeatTickResult, JobStatus, JobTargetType,
    JobTriggerOutcome, JobType, MisfirePolicy, ScheduledJobRecord, UpdateScheduledJobInput,
    ensure_json_object,
};
use crate::automation::repository::AutomationRepository;
use crate::automation::retry::AutomationRetryPolicy;
use crate::core::config::AutomationConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso, parse_utc_timestamp};
use crate::core::types::{AgentStatus, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::observability::{BudgetCheckOutcome, ComputeBudgetChecker};
use crate::storage::insert_outbox_event;

/// Persistent Scheduler (`F1`, `F2`, `F7`, `F9`) and Proactive Heartbeat (`F6`).
#[derive(Clone)]
pub struct SchedulerService {
    repo: AutomationRepository,
    agents: AgentRepository,
    runtime: AgentRuntimeEngine,
    budget_checker: ComputeBudgetChecker,
    events: EventBus,
    config: AutomationConfig,
    in_flight_heartbeats: Arc<Mutex<HashSet<String>>>,
    workflows: Option<WorkflowService>,
}

impl SchedulerService {
    pub fn new(
        repo: AutomationRepository,
        agents: AgentRepository,
        runtime: AgentRuntimeEngine,
        budget_checker: ComputeBudgetChecker,
        events: EventBus,
        config: AutomationConfig,
    ) -> Self {
        Self {
            repo,
            agents,
            runtime,
            budget_checker,
            events,
            config,
            in_flight_heartbeats: Arc::new(Mutex::new(HashSet::new())),
            workflows: None,
        }
    }

    pub fn with_workflows(mut self, workflows: WorkflowService) -> Self {
        self.workflows = Some(workflows);
        self
    }

    /// Create a persistent cron, interval, or one-time scheduled job (`F1`, `F2`, `F7`).
    pub async fn create_job(
        &self,
        mut input: CreateScheduledJobInput,
        idempotency_key: Option<&str>,
        correlation_id: &str,
    ) -> Result<ScheduledJobRecord> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CraftoriaError::validation_field(
                "INVALID_JOB_NAME",
                "name",
                "job name cannot be empty",
                "job name cannot be empty",
            ));
        }
        ensure_json_object(&input.payload_json, "payload_json")?;

        let req_hash = hash_json(&serde_json::json!({
            "name": name,
            "job_type": input.job_type,
            "cron_expr": input.cron_expr,
            "run_at": input.run_at,
            "interval_secs": input.interval_secs,
            "timezone": input.timezone,
            "target_type": input.target_type,
            "target_id": input.target_id,
            "payload_json": input.payload_json,
            "misfire_policy": input.misfire_policy,
        }));
        if let Some(key) = idempotency_key
            && let Some((_, cached)) = self.repo.check_idempotency("jobs", key, &req_hash).await?
            && let Ok(job) = serde_json::from_value::<ScheduledJobRecord>(cached["data"].clone())
        {
            return Ok(job);
        }

        // Validate target exists.
        match input.target_type {
            JobTargetType::AgentTask | JobTargetType::Heartbeat => {
                self.repo.verify_agent_exists(&input.target_id).await?;
            }
            JobTargetType::Workflow => {
                let _ = self.repo.verify_workflow_enabled(&input.target_id).await?;
            }
        }

        let tz = ScheduleTimezone::parse(&input.timezone)?;
        let now_dt = Utc::now();
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);

        let (cron_expr, next_run_at) = match input.job_type {
            JobType::OneTime => {
                if input
                    .cron_expr
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    || input.interval_secs.is_some()
                {
                    return Err(CraftoriaError::validation_field(
                        "INVALID_SCHEDULE",
                        "job_type",
                        "one_time jobs must specify run_at and cannot use cron_expr or interval_secs",
                        "invalid schedule specification for one_time job",
                    ));
                }
                let raw_run_at = input.run_at.as_deref().ok_or_else(|| {
                    CraftoriaError::validation_field(
                        "INVALID_SCHEDULE",
                        "run_at",
                        "one_time job requires run_at timestamp",
                        "missing run_at timestamp",
                    )
                })?;
                let run_dt = parse_utc_timestamp(raw_run_at)?;
                if run_dt <= now_dt && !input.run_if_past {
                    return Err(CraftoriaError::validation_field(
                        "INVALID_SCHEDULE",
                        "run_at",
                        "run_at timestamp must be in the future unless run_if_past is true",
                        "one_time schedule timestamp is in the past",
                    ));
                }
                (
                    None,
                    Some(run_dt.to_rfc3339_opts(SecondsFormat::Millis, true)),
                )
            }
            JobType::Recurring => match (input.cron_expr.as_deref(), input.interval_secs) {
                (Some(expr), None) => {
                    let sched = CronSchedule::parse(expr)?;
                    let next_iso = sched.next_run_after_iso(now_dt, tz)?;
                    (Some(sched.as_str().to_string()), Some(next_iso))
                }
                (None, Some(secs)) => {
                    if secs == 0 {
                        return Err(CraftoriaError::validation_field(
                            "INVALID_SCHEDULE",
                            "interval_secs",
                            "interval_secs must be >= 1",
                            "invalid recurring interval",
                        ));
                    }
                    if let Some(obj) = input.payload_json.as_object_mut() {
                        obj.insert("_interval_secs".to_string(), serde_json::json!(secs));
                    }
                    let next_dt = now_dt + Duration::seconds(secs as i64);
                    (
                        None,
                        Some(next_dt.to_rfc3339_opts(SecondsFormat::Millis, true)),
                    )
                }
                _ => {
                    return Err(CraftoriaError::validation_field(
                        "INVALID_SCHEDULE",
                        "cron_expr",
                        "recurring job requires exactly one of cron_expr or interval_secs",
                        "missing or ambiguous recurring schedule",
                    ));
                }
            },
        };

        let job = ScheduledJobRecord {
            id: format!("job_{}", new_id()),
            name,
            job_type: input.job_type,
            cron_expr,
            timezone: if input.timezone.trim().is_empty() {
                "UTC".to_string()
            } else {
                input.timezone.trim().to_string()
            },
            target_type: input.target_type,
            target_id: input.target_id,
            payload_json: input.payload_json,
            misfire_policy: input.misfire_policy,
            status: JobStatus::Active,
            next_run_at,
            last_run_at: None,
            retry_count: 0,
            created_at: now_iso.clone(),
            updated_at: now_iso,
        };

        let evt = EventEnvelope::new(
            "job.scheduled",
            "scheduler",
            SourceDomain::Agent,
            job.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "job_id": job.id,
                "name": job.name,
                "job_type": job.job_type,
                "next_run_at": job.next_run_at,
                "status": job.status,
            }),
        );

        let mut tx = self.repo.db().begin_write().await?;
        self.repo.insert_job_in_tx(&mut tx, &job).await?;
        insert_outbox_event(&mut tx, &evt).await?;
        if let Some(key) = idempotency_key {
            let cached_body = serde_json::json!({ "data": job });
            self.repo
                .store_idempotency_in_tx(&mut tx, "jobs", key, &req_hash, 201, &cached_body)
                .await?;
        }
        tx.commit().await?;

        self.events.publish(evt);
        Ok(job)
    }

    pub async fn list_jobs(
        &self,
        status: Option<JobStatus>,
        job_type: Option<JobType>,
        limit: usize,
    ) -> Result<Vec<ScheduledJobRecord>> {
        self.repo.list_jobs(status, job_type, limit).await
    }

    pub async fn get_job(&self, job_id: &str) -> Result<Option<ScheduledJobRecord>> {
        self.repo.get_job(job_id).await
    }

    /// Update schedule, pause (`F9`), or resume a scheduled job.
    pub async fn update_job(
        &self,
        job_id: &str,
        input: UpdateScheduledJobInput,
        correlation_id: &str,
    ) -> Result<ScheduledJobRecord> {
        let mut tx = self.repo.db().begin_write().await?;
        let mut job = self
            .repo
            .get_job_in_tx(&mut tx, job_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "JOB_NOT_FOUND",
                    format!("scheduled job '{job_id}' not found"),
                )
            })?;

        let prev_status = job.status;
        let now_dt = Utc::now();
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);

        if let Some(name) = input.name {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                return Err(CraftoriaError::validation_field(
                    "INVALID_JOB_NAME",
                    "name",
                    "job name cannot be empty",
                    "job name cannot be empty",
                ));
            }
            job.name = trimmed;
        }
        if let Some(tz) = input.timezone {
            let _ = ScheduleTimezone::parse(&tz)?;
            job.timezone = tz.trim().to_string();
        }
        if let Some(payload) = input.payload_json {
            ensure_json_object(&payload, "payload_json")?;
            let prev_interval = extract_interval_secs(&job.payload_json);
            job.payload_json = payload;
            if let Some(secs) = prev_interval
                && extract_interval_secs(&job.payload_json).is_none()
                && let Some(obj) = job.payload_json.as_object_mut()
            {
                obj.insert("_interval_secs".to_string(), serde_json::json!(secs));
            }
        }
        if let Some(mp) = input.misfire_policy {
            job.misfire_policy = mp;
        }

        let mut schedule_changed = false;
        if let Some(new_cron) = input.cron_expr {
            if job.job_type != JobType::Recurring {
                return Err(CraftoriaError::validation_field(
                    "INVALID_SCHEDULE",
                    "cron_expr",
                    "cannot set cron_expr on a one_time job",
                    "cannot set cron_expr on a one_time job",
                ));
            }
            job.cron_expr = match new_cron {
                Some(expr) => {
                    let parsed = CronSchedule::parse(&expr)?;
                    if let Some(obj) = job.payload_json.as_object_mut() {
                        obj.remove("_interval_secs");
                    }
                    schedule_changed = true;
                    Some(parsed.as_str().to_string())
                }
                None => None,
            };
        }
        if let Some(secs) = input.interval_secs {
            if job.job_type != JobType::Recurring || secs == 0 {
                return Err(CraftoriaError::validation_field(
                    "INVALID_SCHEDULE",
                    "interval_secs",
                    "interval_secs requires recurring job and value >= 1",
                    "invalid interval_secs",
                ));
            }
            job.cron_expr = None;
            if let Some(obj) = job.payload_json.as_object_mut() {
                obj.insert("_interval_secs".to_string(), serde_json::json!(secs));
            }
            schedule_changed = true;
        }
        if let Some(run_at) = input.run_at {
            if job.job_type != JobType::OneTime {
                return Err(CraftoriaError::validation_field(
                    "INVALID_SCHEDULE",
                    "run_at",
                    "run_at is only valid for one_time jobs",
                    "run_at is only valid for one_time jobs",
                ));
            }
            let dt = parse_utc_timestamp(&run_at)?;
            job.next_run_at = Some(dt.to_rfc3339_opts(SecondsFormat::Millis, true));
            schedule_changed = true;
        }

        if let Some(next_status) = input.status {
            if prev_status == JobStatus::Completed
                && next_status == JobStatus::Active
                && !schedule_changed
            {
                return Err(CraftoriaError::conflict(
                    "INVALID_STATE_TRANSITION",
                    "cannot reactivate a completed one_time job without a new run_at",
                ));
            }
            job.status = next_status;
        }

        if job.status == JobStatus::Active && (schedule_changed || prev_status != JobStatus::Active)
        {
            if prev_status != JobStatus::Active {
                job.retry_count = 0;
            }
            if let Some(next) = compute_next_run_for_job(&job, now_dt)? {
                // Keep future one_time timestamp if already in the future; otherwise use computed.
                let keep_existing_one_time = job.job_type == JobType::OneTime
                    && job
                        .next_run_at
                        .as_deref()
                        .and_then(|s| parse_utc_timestamp(s).ok())
                        .is_some_and(|dt| dt > now_dt);
                if !keep_existing_one_time {
                    job.next_run_at = Some(next);
                }
            }
        }

        job.updated_at = now_iso;
        self.repo.update_job_in_tx(&mut tx, &job).await?;

        let mut emitted = Vec::new();
        if prev_status != job.status {
            let ev_name = match job.status {
                JobStatus::Paused => Some("job.paused"),
                JobStatus::Active if prev_status == JobStatus::Paused => Some("job.resumed"),
                JobStatus::Active => Some("job.scheduled"),
                _ => None,
            };
            if let Some(name) = ev_name {
                let evt = EventEnvelope::new(
                    name,
                    "scheduler",
                    SourceDomain::Agent,
                    job.id.clone(),
                    correlation_id.to_string(),
                    None,
                    serde_json::json!({
                        "job_id": job.id,
                        "status": job.status,
                        "next_run_at": job.next_run_at,
                    }),
                );
                insert_outbox_event(&mut tx, &evt).await?;
                emitted.push(evt);
            }
        }

        tx.commit().await?;
        for evt in emitted {
            self.events.publish(evt);
        }
        Ok(job)
    }

    pub async fn delete_job(&self, job_id: &str) -> Result<()> {
        self.repo.delete_job(job_id).await
    }

    /// Manually trigger a scheduled job immediately (`POST /api/v1/jobs/{id}/trigger`, `F1`).
    pub async fn trigger_job_now(
        &self,
        job_id: &str,
        idempotency_key: Option<&str>,
        correlation_id: &str,
    ) -> Result<JobTriggerOutcome> {
        let scope = format!("job_trigger:{job_id}");
        if let Some(key) = idempotency_key
            && let Some((_, cached)) = self.repo.check_idempotency(&scope, key, job_id).await?
            && let Ok(outcome) = serde_json::from_value::<JobTriggerOutcome>(cached["data"].clone())
        {
            return Ok(outcome);
        }

        let outcome = self
            .execute_job_slot_inner(
                job_id,
                true,
                idempotency_key.map(|k| (scope.as_str(), k)),
                correlation_id,
            )
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "JOB_NOT_FOUND",
                    format!("scheduled job '{job_id}' not found"),
                )
            })?;

        Ok(outcome)
    }

    /// Reconcile persisted jobs on startup (`F7`) without double-firing already executed slots.
    pub async fn reconcile_on_startup(&self) -> Result<usize> {
        let active_jobs = self.repo.list_active_jobs().await?;
        if active_jobs.is_empty() {
            return Ok(0);
        }

        let now_dt = Utc::now();
        let grace = Duration::seconds(self.config.misfire_grace_secs as i64);
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut reconciled = 0usize;

        for mut job in active_jobs {
            let mut changed = false;
            match &job.next_run_at {
                None => {
                    if job.job_type == JobType::OneTime {
                        job.status = JobStatus::Completed;
                        changed = true;
                    } else if let Some(next_iso) = compute_next_run_for_job(&job, now_dt)? {
                        job.next_run_at = Some(next_iso);
                        changed = true;
                    }
                }
                Some(ts) => {
                    if let Ok(next_dt) = parse_utc_timestamp(ts)
                        && next_dt < now_dt - grace
                    {
                        match job.misfire_policy {
                            MisfirePolicy::Skip => {
                                if job.job_type == JobType::OneTime {
                                    job.status = JobStatus::Completed;
                                    job.next_run_at = None;
                                } else {
                                    job.next_run_at = compute_next_run_for_job(&job, now_dt)?;
                                }
                                changed = true;
                                warn!(
                                    job_id = %job.id,
                                    name = %job.name,
                                    "F7 startup reconciliation skipped misfired slot"
                                );
                            }
                            MisfirePolicy::RunOnce => {
                                // Leave due `next_run_at <= now` so the next scheduler tick runs it once.
                            }
                        }
                    }
                }
            }

            if changed {
                job.updated_at = now_iso.clone();
                let mut tx = self.repo.db().begin_write().await?;
                self.repo.update_job_in_tx(&mut tx, &job).await?;
                tx.commit().await?;
                reconciled += 1;
            }
        }

        Ok(reconciled)
    }

    /// Evaluate one scheduler + heartbeat poll tick (used by background worker and deterministic tests).
    pub async fn run_due_tick(&self) -> Result<usize> {
        let now_dt = Utc::now();
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);
        let due_ids = self.repo.list_due_job_ids(&now_iso, 25).await?;
        let mut fired = 0usize;

        for job_id in due_ids {
            let corr = format!("cor_sched_{}", new_id());
            match self.execute_job_slot(&job_id, false, &corr).await {
                Ok(Some(_)) => fired += 1,
                Ok(None) => {}
                Err(err) => {
                    error!(job_id = %job_id, error = %err, "scheduled job execution failed");
                }
            }
        }

        // Evaluate per-agent proactive heartbeats (`agents.heartbeat_interval_sec`, `F6`).
        let hb_agents = self.agents.list_heartbeat_enabled_agents().await?;
        for ag in hb_agents {
            let Some(interval_sec) = ag.heartbeat_interval_sec else {
                continue;
            };
            let is_due = match ag.last_heartbeat_at.as_deref() {
                None => true,
                Some(last_iso) => parse_utc_timestamp(last_iso)
                    .map(|last| now_dt >= last + Duration::seconds(interval_sec))
                    .unwrap_or(true),
            };
            if is_due {
                let corr = format!("cor_hb_{}", new_id());
                if let Err(err) = self.run_heartbeat_tick(&ag.id, None, &corr).await {
                    error!(agent_id = %ag.id, error = %err, "agent heartbeat tick failed");
                } else {
                    fired += 1;
                }
            }
        }

        Ok(fired)
    }

    /// Run a single `F6` Heartbeat tick for `agent_id` (enforcing `W42` Compute Budget, anti-overlap,
    /// and deterministic idle pre-checks before invoking any AI provider).
    pub async fn run_heartbeat_tick(
        &self,
        agent_id: &str,
        payload_override: Option<&Value>,
        correlation_id: &str,
    ) -> Result<HeartbeatTickResult> {
        let Some(agent) = self.agents.get_agent(agent_id).await? else {
            return Err(CraftoriaError::not_found(
                "AGENT_NOT_FOUND",
                format!("agent '{agent_id}' not found"),
            ));
        };
        if !agent.enabled || agent.status == AgentStatus::Disabled {
            return Ok(HeartbeatTickResult {
                agent_id: agent.id,
                status: HeartbeatStatus::AgentDisabled,
                task_id: None,
                reason: "agent is disabled".to_string(),
            });
        }

        // Anti-overlap guard (`F6` Edge Case): skip if another heartbeat is active for this agent.
        {
            let mut guard = self.in_flight_heartbeats.lock().await;
            if !guard.insert(agent.id.clone()) {
                return Ok(HeartbeatTickResult {
                    agent_id: agent.id,
                    status: HeartbeatStatus::SkippedOverlap,
                    task_id: None,
                    reason: "previous heartbeat tick still in progress".to_string(),
                });
            }
        }

        let res = self
            .run_heartbeat_inner(&agent, payload_override, correlation_id)
            .await;

        self.in_flight_heartbeats.lock().await.remove(&agent.id);
        res
    }

    async fn run_heartbeat_inner(
        &self,
        agent: &crate::agent::AgentRecord,
        payload_override: Option<&Value>,
        correlation_id: &str,
    ) -> Result<HeartbeatTickResult> {
        let now_iso = now_utc_iso();

        let active_hb: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tasks WHERE agent_id = ? AND prompt_redacted LIKE '[HEARTBEAT]%' AND status IN ('CREATED', 'PLANNING', 'RUNNING', 'AWAITING_APPROVAL', 'WAITING_FOR_INPUT')",
        )
        .bind(&agent.id)
        .fetch_one(self.repo.db().read_pool())
        .await?;
        if active_hb.0 > 0 {
            return Ok(HeartbeatTickResult {
                agent_id: agent.id.clone(),
                status: HeartbeatStatus::SkippedOverlap,
                task_id: None,
                reason: "active heartbeat task already in progress".to_string(),
            });
        }

        // 1. W42 Compute Budget pre-check BEFORE any AI provider call (`AC-F6-001`).
        if let BudgetCheckOutcome::Exceeded {
            budget_id, reason, ..
        } = self
            .budget_checker
            .check(
                "__heartbeat_precheck__",
                &agent.id,
                agent.workspace_id.as_deref(),
            )
            .await?
        {
            self.agents.touch_heartbeat(&agent.id, &now_iso).await?;
            let mut tx = self.repo.db().begin_write().await?;
            let notif_evt = self
                .repo
                .insert_notification_in_tx(
                    &mut tx,
                    crate::automation::repository::InsertNotificationInput {
                        category: "budget",
                        severity: "warning",
                        title: "Heartbeat paused: compute budget exceeded",
                        body: &reason,
                        target_ref: Some(&agent.id),
                        correlation_id,
                        causation_id: None,
                        hook_depth: 0,
                    },
                )
                .await?;
            let hb_evt = EventEnvelope::new(
                "heartbeat.budget_paused",
                "scheduler",
                SourceDomain::Agent,
                agent.id.clone(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "agent_id": agent.id,
                    "budget_id": budget_id,
                    "reason": reason,
                }),
            );
            insert_outbox_event(&mut tx, &hb_evt).await?;
            tx.commit().await?;

            self.events.publish(notif_evt);
            self.events.publish(hb_evt);
            warn!(agent_id = %agent.id, reason = %reason, "heartbeat skipped: W42 compute budget exhausted");

            return Ok(HeartbeatTickResult {
                agent_id: agent.id.clone(),
                status: HeartbeatStatus::BudgetPaused,
                task_id: None,
                reason,
            });
        }

        // 2. Deterministic pre-check (`FR-F6-002`): inspect active goals or explicit checklist flags.
        let goals = sqlx::query(
            r#"
            SELECT id, title
            FROM goals
            WHERE status = 'active'
              AND (? IS NULL OR workspace_id = ? OR workspace_id IS NULL)
            ORDER BY priority DESC, created_at ASC
            LIMIT 5
            "#,
        )
        .bind(&agent.workspace_id)
        .bind(&agent.workspace_id)
        .fetch_all(self.repo.db().read_pool())
        .await?;

        let force_run = payload_override
            .and_then(|v| v.get("force_run").and_then(Value::as_bool))
            .unwrap_or(false)
            || agent
                .config_json
                .get("heartbeat_always_run")
                .and_then(Value::as_bool)
                .unwrap_or(false);

        if goals.is_empty() && !force_run {
            self.agents.touch_heartbeat(&agent.id, &now_iso).await?;
            debug!(agent_id = %agent.id, "heartbeat pre-check idle; skipping LLM call");
            return Ok(HeartbeatTickResult {
                agent_id: agent.id.clone(),
                status: HeartbeatStatus::NoOpIdle,
                task_id: None,
                reason: "no active goals or watched conditions pending".to_string(),
            });
        }

        let goal_summary = goals
            .iter()
            .map(|r| {
                format!(
                    "- {} ({})",
                    r.get::<String, _>("title"),
                    r.get::<String, _>("id")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let custom_prompt = payload_override
            .and_then(|v| v.get("prompt").and_then(Value::as_str))
            .or_else(|| {
                agent
                    .config_json
                    .get("heartbeat_prompt")
                    .and_then(Value::as_str)
            });

        let prompt = if let Some(p) = custom_prompt {
            if goal_summary.is_empty() {
                format!("[HEARTBEAT] {p}")
            } else {
                format!("[HEARTBEAT] {p}\nActive goals:\n{goal_summary}")
            }
        } else {
            format!("[HEARTBEAT] Review and advance pending goals:\n{goal_summary}")
        };

        let task = self
            .runtime
            .submit_task_with_origin(
                crate::agent::runtime::SubmitTaskInput {
                    agent_id: agent.id.clone(),
                    session_id: None,
                    workspace_id: agent.workspace_id.clone(),
                    goal_id: goals.first().map(|r| r.get::<String, _>("id")),
                    prompt,
                    file_refs: Vec::new(),
                    attachments: Vec::new(),
                    explicit_model_id: None,
                    planning_mode: PlanningMode::Auto,
                    initial_plan: None,
                    max_iterations: Some(5),
                    correlation_id: correlation_id.to_string(),
                    is_subagent: false,
                },
                TaskOrigin::default(),
            )
            .await?;

        self.agents.touch_heartbeat(&agent.id, &now_iso).await?;
        info!(agent_id = %agent.id, task_id = %task.id, "heartbeat spawned proactive task");

        Ok(HeartbeatTickResult {
            agent_id: agent.id.clone(),
            status: HeartbeatStatus::Triggered,
            task_id: Some(task.id),
            reason: "actionable heartbeat conditions met".to_string(),
        })
    }

    /// Atomically claim a scheduled job slot and enqueue its target (`F7` single-transaction guarantee).
    async fn execute_job_slot(
        &self,
        job_id: &str,
        manual_trigger: bool,
        correlation_id: &str,
    ) -> Result<Option<JobTriggerOutcome>> {
        self.execute_job_slot_inner(job_id, manual_trigger, None, correlation_id)
            .await
    }

    async fn execute_job_slot_inner(
        &self,
        job_id: &str,
        manual_trigger: bool,
        manual_idempotency: Option<(&str, &str)>,
        correlation_id: &str,
    ) -> Result<Option<JobTriggerOutcome>> {
        let now_dt = Utc::now();
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);

        let mut tx = self.repo.db().begin_write().await?;
        // Atomic idempotency check inside the SQLite write lock so concurrent manual triggers
        // with the same Idempotency-Key never double-dispatch (`F-21`).
        if let Some((scope, key)) = manual_idempotency
            && let Some((_, cached)) = self
                .repo
                .check_idempotency_in_tx(&mut tx, scope, key, job_id)
                .await?
            && let Ok(outcome) = serde_json::from_value::<JobTriggerOutcome>(cached["data"].clone())
        {
            return Ok(Some(outcome));
        }

        let Some(mut job) = self.repo.get_job_in_tx(&mut tx, job_id).await? else {
            return Ok(None);
        };

        if !manual_trigger {
            if job.status != JobStatus::Active {
                return Ok(None);
            }
            let Some(ref next_iso) = job.next_run_at else {
                return Ok(None);
            };
            if next_iso.as_str() > now_iso.as_str() {
                return Ok(None);
            }
        }

        // Validate target BEFORE advancing `job.status` / `next_run_at` so a failed
        // dispatch never marks a `one_time` job as `completed`.
        if job.target_type == JobTargetType::Heartbeat {
            let agent_row = sqlx::query("SELECT enabled, status FROM agents WHERE id = ?")
                .bind(&job.target_id)
                .fetch_optional(&mut *tx)
                .await?;
            let Some(ar) = agent_row else {
                let msg = format!("target agent '{}' not found", job.target_id);
                let mut fail_evts = Vec::new();
                if !manual_trigger {
                    fail_evts = self
                        .record_dispatch_failure_in_tx(
                            &mut tx,
                            &mut job,
                            now_dt,
                            "AGENT_NOT_FOUND",
                            &msg,
                            correlation_id,
                        )
                        .await?;
                    tx.commit().await?;
                }
                for evt in fail_evts {
                    self.events.publish(evt);
                }
                return Err(CraftoriaError::validation("AGENT_NOT_FOUND", msg));
            };
            if ar.get::<i64, _>("enabled") != 1
                || ar.get::<String, _>("status") == AgentStatus::Disabled.as_str()
            {
                let msg = format!("target agent '{}' is disabled", job.target_id);
                let mut fail_evts = Vec::new();
                if !manual_trigger {
                    fail_evts = self
                        .record_dispatch_failure_in_tx(
                            &mut tx,
                            &mut job,
                            now_dt,
                            "AGENT_DISABLED",
                            &msg,
                            correlation_id,
                        )
                        .await?;
                    tx.commit().await?;
                }
                for evt in fail_evts {
                    self.events.publish(evt);
                }
                return Err(CraftoriaError::validation("AGENT_DISABLED", msg));
            }

            if !manual_trigger {
                match job.job_type {
                    JobType::OneTime => {
                        job.status = JobStatus::Completed;
                        job.next_run_at = None;
                    }
                    JobType::Recurring => {
                        job.next_run_at = compute_next_run_for_job(&job, now_dt)?;
                    }
                }
            }
            job.retry_count = 0;
            job.last_run_at = Some(now_iso.clone());
            job.updated_at = now_iso.clone();

            self.repo.update_job_in_tx(&mut tx, &job).await?;
            let trig_evt = EventEnvelope::new(
                "scheduler.job_triggered",
                "scheduler",
                SourceDomain::Agent,
                job.id.clone(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "job_id": job.id,
                    "target_type": "heartbeat",
                    "target_id": job.target_id,
                }),
            );
            insert_outbox_event(&mut tx, &trig_evt).await?;
            tx.commit().await?;
            self.events.publish(trig_evt);

            let hb = self
                .run_heartbeat_tick(&job.target_id, Some(&job.payload_json), correlation_id)
                .await?;
            let outcome = JobTriggerOutcome {
                job_id: job.id,
                task_id: hb.task_id,
                workflow_run_id: None,
                status: format!("{:?}", hb.status).to_lowercase(),
            };
            if let Some((scope, key)) = manual_idempotency {
                let mut itx = self.repo.db().begin_write().await?;
                self.repo
                    .store_idempotency_in_tx(
                        &mut itx,
                        scope,
                        key,
                        job_id,
                        202,
                        &serde_json::json!({ "data": &outcome }),
                    )
                    .await?;
                itx.commit().await?;
            }
            return Ok(Some(outcome));
        }

        // Prepare AgentTask or Workflow dispatch inside the SAME SQLite write transaction (`F7`).
        let mut events_to_publish = Vec::new();
        let mut triggered_workflow: Option<(String, Value, Value, Option<(String, String)>)> = None;
        let mut spawned_task: Option<(String, Option<String>, PlanningMode, Option<u32>)> = None;
        let mut workflow_run_id: Option<String> = None;

        match job.target_type {
            JobTargetType::AgentTask => {
                let agent_row =
                    sqlx::query("SELECT enabled, status, workspace_id FROM agents WHERE id = ?")
                        .bind(&job.target_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                let Some(ar) = agent_row else {
                    let msg = format!("target agent '{}' not found", job.target_id);
                    let mut fail_evts = Vec::new();
                    if !manual_trigger {
                        fail_evts = self
                            .record_dispatch_failure_in_tx(
                                &mut tx,
                                &mut job,
                                now_dt,
                                "AGENT_NOT_FOUND",
                                &msg,
                                correlation_id,
                            )
                            .await?;
                        tx.commit().await?;
                    }
                    for evt in fail_evts {
                        self.events.publish(evt);
                    }
                    return Err(CraftoriaError::validation("AGENT_NOT_FOUND", msg));
                };
                if ar.get::<i64, _>("enabled") != 1
                    || ar.get::<String, _>("status") == AgentStatus::Disabled.as_str()
                {
                    let msg = format!("target agent '{}' is disabled", job.target_id);
                    let mut fail_evts = Vec::new();
                    if !manual_trigger {
                        fail_evts = self
                            .record_dispatch_failure_in_tx(
                                &mut tx,
                                &mut job,
                                now_dt,
                                "AGENT_DISABLED",
                                &msg,
                                correlation_id,
                            )
                            .await?;
                        tx.commit().await?;
                    }
                    for evt in fail_evts {
                        self.events.publish(evt);
                    }
                    return Err(CraftoriaError::validation("AGENT_DISABLED", msg));
                }

                let agent_workspace_id: Option<String> = ar.get("workspace_id");
                let prompt = job
                    .payload_json
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Execute scheduled job '{}'", job.name));
                let workspace_id = job
                    .payload_json
                    .get("workspace_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(agent_workspace_id);
                let session_id = job
                    .payload_json
                    .get("session_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let goal_id = job
                    .payload_json
                    .get("goal_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let explicit_model_id = job
                    .payload_json
                    .get("model_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let max_iterations = job
                    .payload_json
                    .get("max_iterations")
                    .and_then(Value::as_u64)
                    .map(|v| v as u32);
                let planning_mode = job
                    .payload_json
                    .get("planning_mode")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or(PlanningMode::Auto);

                let (task, task_evt) = self
                    .runtime
                    .tasks()
                    .create_task_in_tx(
                        &mut tx,
                        CreateTaskRowInput {
                            session_id,
                            agent_id: job.target_id.clone(),
                            workspace_id,
                            goal_id,
                            parent_task_id: None,
                            correlation_id: correlation_id.to_string(),
                            prompt,
                            initial_plan: None,
                        },
                        TaskOrigin {
                            scheduled_job_id: Some(job.id.clone()),
                            workflow_run_id: None,
                            causation_id: None,
                            hook_depth: 0,
                            batch_id: None,
                        },
                    )
                    .await?;
                events_to_publish.push(task_evt);
                spawned_task = Some((task.id, explicit_model_id, planning_mode, max_iterations));
            }
            JobTargetType::Workflow => {
                let wf_row =
                    sqlx::query("SELECT definition_json, enabled FROM workflows WHERE id = ?")
                        .bind(&job.target_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                let Some(wf_row) = wf_row else {
                    let msg = format!("workflow '{}' not found", job.target_id);
                    let mut fail_evts = Vec::new();
                    if !manual_trigger {
                        fail_evts = self
                            .record_dispatch_failure_in_tx(
                                &mut tx,
                                &mut job,
                                now_dt,
                                "WORKFLOW_NOT_FOUND",
                                &msg,
                                correlation_id,
                            )
                            .await?;
                        tx.commit().await?;
                    }
                    for evt in fail_evts {
                        self.events.publish(evt);
                    }
                    return Err(CraftoriaError::not_found("WORKFLOW_NOT_FOUND", msg));
                };
                let enabled: i64 = wf_row.get("enabled");
                if enabled != 1 {
                    let msg = format!("workflow '{}' is disabled", job.target_id);
                    let mut fail_evts = Vec::new();
                    if !manual_trigger {
                        fail_evts = self
                            .record_dispatch_failure_in_tx(
                                &mut tx,
                                &mut job,
                                now_dt,
                                "WORKFLOW_DISABLED",
                                &msg,
                                correlation_id,
                            )
                            .await?;
                        tx.commit().await?;
                    }
                    for evt in fail_evts {
                        self.events.publish(evt);
                    }
                    return Err(CraftoriaError::conflict("WORKFLOW_DISABLED", msg));
                }
                let def: Value = serde_json::from_str(&wf_row.get::<String, _>("definition_json"))
                    .unwrap_or_else(|_| serde_json::json!({}));

                let (wfr_id, wf_evt) = self
                    .repo
                    .create_workflow_run_in_tx(
                        &mut tx,
                        &job.target_id,
                        "cron",
                        &serde_json::json!({ "payload": job.payload_json }),
                        correlation_id,
                        None,
                    )
                    .await?;
                events_to_publish.push(wf_evt);
                workflow_run_id = Some(wfr_id.clone());

                if let Some((agent_id, step_prompt)) =
                    extract_entry_workflow_step(&def, &job.payload_json)
                {
                    let (task, task_evt) = self
                        .runtime
                        .tasks()
                        .create_task_in_tx(
                            &mut tx,
                            CreateTaskRowInput {
                                session_id: None,
                                agent_id,
                                workspace_id: job
                                    .payload_json
                                    .get("workspace_id")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                goal_id: None,
                                parent_task_id: None,
                                correlation_id: correlation_id.to_string(),
                                prompt: step_prompt,
                                initial_plan: None,
                            },
                            TaskOrigin {
                                scheduled_job_id: Some(job.id.clone()),
                                workflow_run_id: Some(wfr_id.clone()),
                                causation_id: None,
                                hook_depth: 0,
                                batch_id: None,
                            },
                        )
                        .await?;
                    events_to_publish.push(task_evt);
                    let entry_step_id =
                        extract_entry_step_id(&def).unwrap_or_else(|| "step_1".into());
                    triggered_workflow = Some((
                        wfr_id,
                        def,
                        job.payload_json.clone(),
                        Some((entry_step_id, task.id.clone())),
                    ));
                    spawned_task = Some((task.id, None, PlanningMode::Auto, None));
                } else {
                    triggered_workflow = Some((wfr_id, def, job.payload_json.clone(), None));
                }
            }
            JobTargetType::Heartbeat => unreachable!(),
        }

        // Advance persistent schedule cursor only AFTER target dispatch succeeds (`F7`).
        if !manual_trigger {
            match job.job_type {
                JobType::OneTime => {
                    job.status = JobStatus::Completed;
                    job.next_run_at = None;
                }
                JobType::Recurring => {
                    job.next_run_at = compute_next_run_for_job(&job, now_dt)?;
                }
            }
        }
        job.retry_count = 0;
        job.last_run_at = Some(now_iso.clone());
        job.updated_at = now_iso;
        self.repo.update_job_in_tx(&mut tx, &job).await?;

        let trig_evt = EventEnvelope::new(
            "scheduler.job_triggered",
            "scheduler",
            SourceDomain::Agent,
            job.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "job_id": job.id,
                "task_id": spawned_task.as_ref().map(|t| &t.0),
                "workflow_run_id": workflow_run_id,
                "next_run_at": job.next_run_at,
                "status": job.status,
            }),
        );
        let started_evt = EventEnvelope::new(
            "job.started",
            "scheduler",
            SourceDomain::Agent,
            job.id.clone(),
            correlation_id.to_string(),
            Some(trig_evt.event_id.clone()),
            serde_json::json!({
                "job_id": job.id,
                "task_id": spawned_task.as_ref().map(|t| &t.0),
                "workflow_run_id": workflow_run_id,
            }),
        );
        insert_outbox_event(&mut tx, &trig_evt).await?;
        insert_outbox_event(&mut tx, &started_evt).await?;
        events_to_publish.push(trig_evt);
        events_to_publish.push(started_evt);

        let outcome = JobTriggerOutcome {
            job_id: job.id.clone(),
            task_id: spawned_task.as_ref().map(|t| t.0.clone()),
            workflow_run_id: workflow_run_id.clone(),
            status: "CREATED".to_string(),
        };
        if let Some((scope, key)) = manual_idempotency {
            self.repo
                .store_idempotency_in_tx(
                    &mut tx,
                    scope,
                    key,
                    job_id,
                    202,
                    &serde_json::json!({ "data": &outcome }),
                )
                .await?;
        }

        tx.commit().await?;

        for evt in events_to_publish {
            self.events.publish(evt);
        }

        if let Some((tid, model_id, planning_mode, max_iter)) = spawned_task {
            if !manual_trigger {
                self.spawn_job_task_retry_observer(
                    job.id.clone(),
                    tid.clone(),
                    correlation_id.to_string(),
                );
            }
            self.runtime
                .spawn_existing_task(tid, model_id, planning_mode, Vec::new(), max_iter)
                .await;
        }
        if let Some((wfr_id, wf_def, wf_inputs, entry_task)) = triggered_workflow
            && let Some(ref wf_svc) = self.workflows
        {
            let _ = wf_svc
                .spawn_existing_run_driver(
                    wfr_id,
                    wf_def,
                    wf_inputs,
                    entry_task,
                    correlation_id.to_string(),
                )
                .await;
        }

        Ok(Some(outcome))
    }

    /// Observes the asynchronous outcome of a scheduled job's task so transient task failures
    /// reschedule bounded retries on the job (`F8`, `F-21`).
    fn spawn_job_task_retry_observer(
        &self,
        job_id: String,
        task_id: String,
        correlation_id: String,
    ) {
        let sched = self.clone();
        let mut rx = self.events.subscribe();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3600);
            loop {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    ev = rx.recv() => {
                        match ev {
                            Ok(env) if env.aggregate_id == task_id => {
                                if env.event_type == "task.completed" || env.event_type == "task.cancelled" {
                                    break;
                                }
                                if env.event_type == "task.failed" {
                                    let err_code = env
                                        .payload
                                        .get("code")
                                        .and_then(Value::as_str)
                                        .unwrap_or("TASK_FAILED");
                                    let err_msg = env
                                        .payload
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("scheduled job task failed");
                                    if let Ok(mut tx) = sched.repo.db().begin_write().await {
                                        if let Ok(Some(mut j)) = sched.repo.get_job_in_tx(&mut tx, &job_id).await {
                                            // Only re-schedule if not manually paused/disabled.
                                            if j.status != JobStatus::Paused && j.status != JobStatus::Disabled {
                                                if let Ok(evts) = sched
                                                    .record_dispatch_failure_in_tx(
                                                        &mut tx,
                                                        &mut j,
                                                        Utc::now(),
                                                        err_code,
                                                        err_msg,
                                                        &correlation_id,
                                                    )
                                                    .await
                                                {
                                                    if tx.commit().await.is_ok() {
                                                        for e in evts {
                                                            sched.events.publish(e);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                if let Ok(Some(t)) = sched.runtime.tasks().get_task(&task_id).await {
                                    if matches!(
                                        t.status,
                                        crate::core::TaskStatus::Completed
                                            | crate::core::TaskStatus::Cancelled
                                            | crate::core::TaskStatus::Failed
                                    ) {
                                        break;
                                    }
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
    }

    async fn record_dispatch_failure_in_tx(
        &self,
        tx: &mut SqliteConnection,
        job: &mut ScheduledJobRecord,
        now_dt: DateTime<Utc>,
        error_code: &str,
        error_msg: &str,
        correlation_id: &str,
    ) -> Result<Vec<EventEnvelope>> {
        let now_iso = now_dt.to_rfc3339_opts(SecondsFormat::Millis, true);
        let max_attempts = self.config.retry_max_attempts.max(1);
        job.retry_count = job.retry_count.saturating_add(1);
        job.updated_at = now_iso;

        let mut events = Vec::new();
        if job.retry_count < max_attempts {
            let policy = AutomationRetryPolicy::from(&self.config);
            let delay = policy.next_jittered_delay(job.retry_count - 1, None);
            let chrono_delay = Duration::from_std(delay)
                .unwrap_or_else(|_| Duration::milliseconds(self.config.retry_max_delay_ms as i64));
            let retry_at = now_dt + chrono_delay;
            job.next_run_at = Some(retry_at.to_rfc3339_opts(SecondsFormat::Millis, true));
            // Keep Active for both one_time and recurring so bounded retries can execute.
            job.status = JobStatus::Active;

            let retry_evt = EventEnvelope::new(
                "job.retry_scheduled",
                "scheduler",
                SourceDomain::Agent,
                job.id.clone(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "job_id": job.id,
                    "retry_count": job.retry_count,
                    "max_attempts": max_attempts,
                    "next_run_at": job.next_run_at,
                    "error_code": error_code,
                    "error": error_msg,
                }),
            );
            insert_outbox_event(&mut *tx, &retry_evt).await?;
            events.push(retry_evt);
        } else {
            // Exhausted retry_max_attempts: disable job rather than marking Completed or tight-looping.
            job.status = JobStatus::Disabled;
            if job.job_type == JobType::Recurring {
                job.next_run_at = compute_next_run_for_job(job, now_dt)?;
            }

            let failed_evt = EventEnvelope::new(
                "job.failed",
                "scheduler",
                SourceDomain::Agent,
                job.id.clone(),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "job_id": job.id,
                    "retry_count": job.retry_count,
                    "max_attempts": max_attempts,
                    "status": job.status,
                    "error_code": error_code,
                    "error": error_msg,
                }),
            );
            insert_outbox_event(&mut *tx, &failed_evt).await?;
            let failed_evt_id = failed_evt.event_id.clone();
            events.push(failed_evt);

            let notif_evt = self
                .repo
                .insert_notification_in_tx(
                    &mut *tx,
                    crate::automation::repository::InsertNotificationInput {
                        category: "task",
                        severity: "error",
                        title: &format!(
                            "Scheduled job '{}' disabled after failed retries",
                            job.name
                        ),
                        body: error_msg,
                        target_ref: Some(&job.id),
                        correlation_id,
                        causation_id: Some(&failed_evt_id),
                        hook_depth: 0,
                    },
                )
                .await?;
            events.push(notif_evt);
        }

        self.repo.update_job_in_tx(&mut *tx, job).await?;
        Ok(events)
    }
}

/// Selects the entry step for pre-creating an initial task ONLY when the workflow has
/// a single unconditional root `agent_task` step. Any workflow with a leading
/// `approval_gate`, multiple root steps, conditional root step, or non-agent root step
/// returns `None` so `WorkflowService` drives the full DAG and enforces all gates (`F-08`).
fn select_safe_single_entry_step(def: &Value) -> Option<&Value> {
    let steps = def.get("steps").and_then(Value::as_array)?;
    let roots: Vec<&Value> = steps
        .iter()
        .filter(|s| {
            s.get("depends_on")
                .and_then(Value::as_array)
                .is_none_or(|deps| deps.is_empty())
        })
        .collect();
    if roots.len() != 1 {
        return None;
    }
    let root = roots[0];
    let step_type = root
        .get("step_type")
        .and_then(Value::as_str)
        .unwrap_or("agent_task");
    if step_type != "agent_task" {
        return None;
    }
    if root.get("condition").is_some_and(|c| !c.is_null()) {
        return None;
    }
    let agent_id = root.get("agent_id").and_then(Value::as_str)?;
    if agent_id.trim().is_empty() {
        return None;
    }
    Some(root)
}

pub(crate) fn extract_entry_step_id(def: &Value) -> Option<String> {
    let first = select_safe_single_entry_step(def)?;
    first.get("id").and_then(Value::as_str).map(str::to_string)
}

pub(crate) fn extract_entry_workflow_step(
    def: &Value,
    payload: &Value,
) -> Option<(String, String)> {
    let first = select_safe_single_entry_step(def)?;
    let agent_id = first.get("agent_id")?.as_str()?.to_string();
    let step_id = first.get("id").and_then(Value::as_str).unwrap_or("step_1");
    let prompt = payload
        .get("prompt")
        .and_then(Value::as_str)
        .or_else(|| first.get("prompt").and_then(Value::as_str))
        .or_else(|| first.get("description").and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| format!("Execute workflow step '{step_id}'"));
    Some((agent_id, prompt))
}

fn extract_interval_secs(payload: &Value) -> Option<u64> {
    payload
        .get("_interval_secs")
        .or_else(|| payload.get("interval_secs"))
        .and_then(Value::as_u64)
}

fn compute_next_run_for_job(
    job: &ScheduledJobRecord,
    after_utc: DateTime<Utc>,
) -> Result<Option<String>> {
    match job.job_type {
        JobType::OneTime => Ok(job.next_run_at.clone()),
        JobType::Recurring => {
            if let Some(expr) = &job.cron_expr {
                let sched = CronSchedule::parse(expr)?;
                let tz = ScheduleTimezone::parse(&job.timezone)?;
                Ok(Some(sched.next_run_after_iso(after_utc, tz)?))
            } else if let Some(secs) = extract_interval_secs(&job.payload_json) {
                let next_dt = after_utc + Duration::seconds(secs.max(1) as i64);
                Ok(Some(next_dt.to_rfc3339_opts(SecondsFormat::Millis, true)))
            } else {
                Ok(None)
            }
        }
    }
}

pub(crate) fn hash_json(val: &Value) -> String {
    let serialized = serde_json::to_string(val).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(serialized.as_bytes());
    hex::encode(hasher.finalize())
}
