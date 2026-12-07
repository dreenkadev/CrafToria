pub mod cron;
pub mod hooks;
pub mod models;
pub mod repository;
pub mod retry;
pub mod scheduler;
pub mod webhooks;

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use tracing::warn;

pub use cron::{CronSchedule, ScheduleTimezone};
pub use hooks::{EventHookService, spawn_hook_listener};
pub use models::{
    CreateEventHookInput, CreateScheduledJobInput, CreateWebhookInput, EventHookRecord,
    HeartbeatStatus, HeartbeatTickResult, HookActionType, HookExecutionRecord, JobStatus,
    JobTargetType, JobTriggerOutcome, JobType, MisfirePolicy, ScheduledJobRecord,
    UpdateEventHookInput, UpdateScheduledJobInput, UpdateWebhookInput, WebhookIngressOutcome,
    WebhookRecord, WebhookTargetType,
};
pub use repository::AutomationRepository;
pub use retry::{
    AutomationRetryPolicy, ErrorRetryClass, RetryAttemptOutcome, classify_craftoria_error,
    classify_http_status, classify_provider_error, execute_with_retry, is_tool_safe_to_auto_retry,
};
pub use scheduler::SchedulerService;
pub use webhooks::{WebhookService, compute_hmac_signature};

use crate::agent::AgentRepository;
use crate::agent::runtime::AgentRuntimeEngine;
use crate::core::config::AutomationConfig;
use crate::core::error::Result;
use crate::events::EventBus;
use crate::observability::ComputeBudgetChecker;
use crate::security::audit::AuditLogger;
use crate::security::redaction::SecretStore;
use crate::storage::Database;

/// Coordinated Category F (`F1`–`F9`) Automation & Scheduling subsystem.
/// Automatically cancels background Tokio scheduler and event-hook workers on shutdown or drop.
#[derive(Clone)]
pub struct AutomationService {
    pub repo: AutomationRepository,
    pub scheduler: SchedulerService,
    pub hooks: EventHookService,
    pub webhooks: WebhookService,
    shutdown: Arc<ShutdownGuard>,
}

struct ShutdownGuard {
    token: CancellationToken,
}

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

impl AutomationService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        agents: AgentRepository,
        runtime: AgentRuntimeEngine,
        budget_checker: ComputeBudgetChecker,
        secrets: Arc<dyn SecretStore>,
        audit: AuditLogger,
        events: EventBus,
        config: AutomationConfig,
    ) -> Self {
        let repo = AutomationRepository::new(db);
        let scheduler = SchedulerService::new(
            repo.clone(),
            agents,
            runtime.clone(),
            budget_checker,
            events.clone(),
            config.clone(),
        );
        let hooks = EventHookService::new(
            repo.clone(),
            runtime.clone(),
            audit.clone(),
            events.clone(),
            config.clone(),
        );
        let webhooks = WebhookService::new(repo.clone(), runtime, secrets, audit, events, config);

        Self {
            repo,
            scheduler,
            hooks,
            webhooks,
            shutdown: Arc::new(ShutdownGuard {
                token: CancellationToken::new(),
            }),
        }
    }

    pub fn with_workflows(mut self, workflows: crate::agent::WorkflowService) -> Self {
        self.scheduler = self.scheduler.with_workflows(workflows.clone());
        self.hooks = self.hooks.with_workflows(workflows.clone());
        self.webhooks = self.webhooks.with_workflows(workflows);
        self
    }

    /// Run `F7` startup schedule reconciliation and start background Tokio workers (`F1`, `F2`, `F4`, `F6`).
    pub async fn start_background_workers(
        &self,
        events: &EventBus,
        poll_interval: Duration,
    ) -> Result<usize> {
        let reconciled = self.scheduler.reconcile_on_startup().await?;
        let token = self.shutdown.token.clone();

        // Start F4 EventBus hook listener.
        spawn_hook_listener(self.hooks.clone(), events.subscribe(), token.clone());

        // Start F1/F2/F6/F7 persistent scheduler loop.
        let sched = self.scheduler.clone();
        let interval_dur = poll_interval.max(Duration::from_millis(25));
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval_at(tokio::time::Instant::now() + interval_dur, interval_dur);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = ticker.tick() => {
                        if token.is_cancelled() {
                            break;
                        }
                        if let Err(err) = sched.run_due_tick().await {
                            if token.is_cancelled() {
                                break;
                            }
                            warn!(error = %err, "scheduler poll tick encountered error");
                        }
                    }
                }
            }
        });

        Ok(reconciled)
    }

    pub fn shutdown(&self) {
        self.shutdown.token.cancel();
    }
}
