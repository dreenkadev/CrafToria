pub mod agent;
pub mod api;
pub mod automation;
pub mod channels;
pub mod contracts;
pub mod core;
pub mod events;
pub mod extensibility;
pub mod memory;
pub mod multimodal;
pub mod observability;
pub mod plugins;
pub mod providers;
pub mod sdk;
pub mod security;
pub mod skills;
pub mod storage;
pub mod tools;
pub mod workspace;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;

use crate::agent::context::{ContextCompactor, ContextManager};
use crate::agent::history::{ConversationHistoryService, MessageRepository};
use crate::agent::runtime::{
    ActiveTaskRegistry, AgentRuntimeEngine, PlannerService, TaskRepository,
};
use crate::agent::session::{SessionRepository, SessionService};
use crate::agent::{
    AgentRepository, BatchService, GoalService, OrchestratorService, WorkflowService,
    register_multi_agent_tools,
};
use crate::api::extractors::IdempotencyCache;
use crate::api::rate_limit::GatewayRateLimiter;
use crate::automation::AutomationService;
use crate::channels::{ChannelManager, ChannelManagerDeps, NotificationService};
use crate::contracts::{MemoryPort, SkillPort, SqliteWorkspacePort, WorkspacePort};
use crate::core::{AppConfig, ConfigStore, Result};
use crate::events::EventBus;
use crate::extensibility::ImportExportService;
use crate::memory::{MemoryPortAdapter, MemoryService, MemoryServiceConfig};
use crate::multimodal::MultimodalService;
use crate::observability::{
    ComputeBudgetChecker, ErrorTracker, RuntimeMonitor, StructuredLogService, TraceService,
    UsageTracker, global_log_buffer, set_global_log_redactor,
};
use crate::plugins::{PluginService, PluginServiceDeps};
use crate::providers::adapters::AdapterRegistry;
use crate::providers::{ModelFallbackExecutor, ProviderRegistry, ProviderRouter};
use crate::security::{
    ApprovalService, AuditLogger, AuthService, EncryptedVaultSecretStore, InMemorySecretStore,
    PermissionEvaluator, SecretRedactor, SecretStore,
};
use crate::skills::{SelfLearningEngine, SkillPortAdapter, SkillService, register_skill_tools};
use crate::storage::{DataExportService, Database, SqliteStorage};
use crate::tools::{
    BrowserManager, ExecutionLogService, McpManager, ProcessManager, SsrfPolicy, ToolExecutor,
    ToolRegistry, register_category_d_tools, register_category_g_tools, register_category_j_tools,
    reload_persisted_custom_tools,
};
use crate::workspace::{
    ArtifactService, CheckpointService, GitService, PatchService, WorkspaceService,
};

/// Shared modular-monolith application state holding all Category A–L services and ports.
pub struct AppState {
    pub config: AppConfig,
    pub config_store: ConfigStore,
    pub started_at: Instant,
    pub db: Database,
    pub events: EventBus,
    pub redactor: SecretRedactor,
    pub secrets: Arc<dyn SecretStore>,
    pub audit: AuditLogger,
    pub auth: AuthService,
    pub permissions: PermissionEvaluator,
    pub approvals: ApprovalService,
    pub agents: AgentRepository,
    pub sessions: SessionService,
    pub history: ConversationHistoryService,
    pub memory: MemoryService,
    pub skills: SkillService,
    pub plugins: PluginService,
    pub import_export: ImportExportService,
    pub workspaces_svc: WorkspaceService,
    pub checkpoints: CheckpointService,
    pub patches: PatchService,
    pub git: GitService,
    pub artifacts: ArtifactService,
    pub tools_registry: ToolRegistry,
    pub process_manager: ProcessManager,
    pub ssrf_policy: SsrfPolicy,
    pub browser_manager: BrowserManager,
    pub mcp_manager: McpManager,
    pub execution_logs: ExecutionLogService,
    pub usage_tracker: UsageTracker,
    pub budget_checker: ComputeBudgetChecker,
    pub logs: StructuredLogService,
    pub errors: ErrorTracker,
    pub traces: TraceService,
    pub monitor: RuntimeMonitor,
    pub providers_registry: ProviderRegistry,
    pub adapter_registry: AdapterRegistry,
    pub provider_router: ProviderRouter,
    pub fallback_executor: ModelFallbackExecutor,
    pub multimodal: MultimodalService,
    pub runtime: AgentRuntimeEngine,
    pub orchestrator: OrchestratorService,
    pub goals: GoalService,
    pub batches: BatchService,
    pub workflows: WorkflowService,
    pub self_learning: SelfLearningEngine,
    pub data_export: DataExportService,
    pub automation: AutomationService,
    pub notifications: NotificationService,
    pub channels: ChannelManager,
    pub rate_limiter: GatewayRateLimiter,
    pub idempotency: IdempotencyCache,
    notifications_shutdown: tokio_util::sync::CancellationToken,
    observability_shutdown: tokio_util::sync::CancellationToken,
}

/// Optional external domain port overrides (allowing test doubles to be wired cleanly
/// without modifying Category A or Category B internals).
#[derive(Default)]
pub struct CraftoriaPorts {
    pub memory: Option<Arc<dyn MemoryPort>>,
    pub skills: Option<Arc<dyn SkillPort>>,
    pub workspaces: Option<Arc<dyn WorkspacePort>>,
    pub secrets: Option<Arc<dyn SecretStore>>,
}

impl AppState {
    pub async fn initialize(config: AppConfig, ports: CraftoriaPorts) -> Result<Arc<Self>> {
        Self::initialize_with_mode(config, ports, true).await
    }

    /// Lightweight initialization for one-shot CLI subcommands (`F-07`):
    /// skips K6 crash recovery (which would pause another live server's tasks),
    /// skips MCP external server connections, and skips spawning background daemon
    /// workers (scheduler, hooks, notifications, channels, observability monitor).
    pub async fn initialize_cli(config: AppConfig, ports: CraftoriaPorts) -> Result<Arc<Self>> {
        Self::initialize_with_mode(config, ports, false).await
    }

    async fn initialize_with_mode(
        config: AppConfig,
        ports: CraftoriaPorts,
        start_daemons: bool,
    ) -> Result<Arc<Self>> {
        config.validate()?;
        let db = Database::connect(&config.database).await?;
        let events = EventBus::new(config.runtime.event_bus_capacity);
        let redactor = SecretRedactor::new();
        set_global_log_redactor(redactor.clone());

        let secrets: Arc<dyn SecretStore> = match ports.secrets {
            Some(s) => s,
            None => {
                let db_str = config.database.path.to_string_lossy();
                if db_str == ":memory:" || db_str.contains("mode=memory") {
                    Arc::new(InMemorySecretStore::new(db.clone(), redactor.clone()))
                } else {
                    Arc::new(
                        EncryptedVaultSecretStore::open_or_create(
                            db.clone(),
                            redactor.clone(),
                            config.effective_vault_path(),
                            config.effective_master_key_path(),
                            &config.secrets.master_key_env,
                            None,
                        )
                        .await?,
                    )
                }
            }
        };
        let audit = AuditLogger::new(db.clone(), redactor.clone());
        let rate_limiter = GatewayRateLimiter::default();
        let auth = AuthService::new(db.clone(), audit.clone())
            .with_events(events.clone())
            .with_rate_limiter(rate_limiter.clone());
        let permissions = PermissionEvaluator::new(db.clone());
        let approvals =
            ApprovalService::new(db.clone(), events.clone(), audit.clone(), redactor.clone())
                .with_timeout_secs(config.runtime.approval_timeout_secs);

        let memory_storage = SqliteStorage::from_database(db.clone());
        let memory_service = MemoryService::new(
            memory_storage,
            redactor.clone(),
            events.clone(),
            MemoryServiceConfig::default(),
        );
        let memory: Arc<dyn MemoryPort> = ports
            .memory
            .unwrap_or_else(|| Arc::new(MemoryPortAdapter::new(Arc::new(memory_service.clone()))));
        let agents = AgentRepository::new(db.clone()).with_services(events.clone(), audit.clone());
        let workspaces: Arc<dyn WorkspacePort> = ports
            .workspaces
            .unwrap_or_else(|| Arc::new(SqliteWorkspacePort::new(db.clone())));

        let session_repo = SessionRepository::new(db.clone());
        let sessions = SessionService::new(session_repo, events.clone(), redactor.clone());
        let msg_repo = MessageRepository::new(db.clone());
        let history = ConversationHistoryService::new(msg_repo, events.clone(), redactor.clone());

        // Initialize Tool Registry (`D1`), built-in/custom/MCP tool registrations (`D2`–`D10`)
        // before SkillService & SkillValidator (`C6`) so tool lookups see all active tools.
        let tools_registry = ToolRegistry::new(db.clone(), permissions.clone());
        let ssrf_policy = SsrfPolicy::with_allow_private(config.tools.allow_private_network);
        let process_manager = ProcessManager::new(
            config.tools.max_concurrent_processes,
            config.runtime.tool_output_cap_bytes,
            config.tools.max_process_memory_bytes,
            redactor.clone(),
        )
        .with_sandbox_limits(
            config.tools.max_process_cpu_secs,
            config.tools.sandbox_strict,
        );
        let browser_manager = BrowserManager::new(
            db.clone(),
            ssrf_policy.clone(),
            config.tools.browser_driver_url.clone(),
            config.tools.browser_binary.clone(),
            Some(config.effective_artifacts_dir()),
        )
        .with_events(events.clone());
        let checkpoints = CheckpointService::new(
            db.clone(),
            events.clone(),
            audit.clone(),
            config.effective_checkpoints_dir(),
            config.workspace.checkpoint_retention_max_per_workspace,
        );
        let workspaces_svc = WorkspaceService::new(
            db.clone(),
            events.clone(),
            audit.clone(),
            checkpoints.clone(),
            config.database.path.clone(),
            config.workspace.max_file_read_bytes,
        );
        let patches = PatchService::new(db.clone(), checkpoints.clone());
        let git = GitService::new(
            db.clone(),
            process_manager.clone(),
            redactor.clone(),
            audit.clone(),
            Duration::from_secs(config.workspace.git_timeout_secs),
        );
        let artifacts = ArtifactService::new(
            db.clone(),
            events.clone(),
            audit.clone(),
            config.effective_artifacts_dir(),
        );
        register_category_d_tools(
            &tools_registry,
            &config.tools,
            &process_manager,
            &ssrf_policy,
            &browser_manager,
            config.runtime.tool_timeout_secs,
        );
        register_category_g_tools(&tools_registry, &checkpoints, &patches, &git, &artifacts);
        let _reloaded_custom = reload_persisted_custom_tools(
            &db,
            &tools_registry,
            &process_manager,
            &ssrf_policy,
            &secrets,
            &redactor,
            config.runtime.tool_timeout_secs,
        )
        .await?;

        let mcp_manager = McpManager::new(
            db.clone(),
            tools_registry.clone(),
            process_manager.clone(),
            ssrf_policy.clone(),
            secrets.clone(),
            redactor.clone(),
            audit.clone(),
            events.clone(),
            Duration::from_secs(config.tools.mcp_request_timeout_secs),
        );
        if start_daemons {
            let _ = mcp_manager.connect_enabled_servers().await;
        }
        let execution_logs = ExecutionLogService::new(db.clone());

        let skills_service = SkillService::new(
            db.clone(),
            agents.clone(),
            permissions.clone(),
            audit.clone(),
            redactor.clone(),
            events.clone(),
            config.effective_skills_dir(),
            &config.skills,
        );
        register_skill_tools(&tools_registry, skills_service.clone());
        let skills: Arc<dyn SkillPort> = ports
            .skills
            .unwrap_or_else(|| Arc::new(SkillPortAdapter::new(skills_service.clone())));

        let tool_executor = ToolExecutor::new(
            db.clone(),
            tools_registry.clone(),
            permissions.clone(),
            approvals.clone(),
            audit.clone(),
            redactor.clone(),
            events.clone(),
            Duration::from_secs(config.runtime.tool_timeout_secs),
            Duration::from_secs(config.runtime.approval_timeout_secs),
            config.runtime.tool_output_cap_bytes,
        )
        .with_managers(process_manager.clone(), browser_manager.clone());

        let providers_registry = ProviderRegistry::new(
            db.clone(),
            secrets.clone(),
            config.providers.allow_private_endpoints,
        );
        let adapter_registry = AdapterRegistry::new();
        let provider_router = ProviderRouter::new(
            db.clone(),
            providers_registry.clone(),
            adapter_registry.clone(),
            config.providers.clone(),
        );
        let usage_tracker = UsageTracker::new(db.clone(), events.clone());
        let budget_checker = ComputeBudgetChecker::new(db.clone());
        let observability_shutdown = tokio_util::sync::CancellationToken::new();
        let log_buffer = global_log_buffer();
        log_buffer.set_capacity(config.observability.log_buffer_capacity);
        let logs = StructuredLogService::new(
            db.clone(),
            redactor.clone(),
            log_buffer,
            config.observability.persist_logs_to_db,
            &config.observability.log_persist_min_level,
        );
        if start_daemons {
            logs.spawn_db_persister(
                observability_shutdown.clone(),
                &config.observability.log_persist_min_level,
            );
        }
        let errors = ErrorTracker::new(db.clone(), redactor.clone(), events.clone());
        let traces = TraceService::new(
            db.clone(),
            redactor.clone(),
            errors.clone(),
            logs.clone(),
            usage_tracker.clone(),
        );
        let monitor = RuntimeMonitor::new(Instant::now());
        let tool_executor = tool_executor.with_observability(errors.clone(), traces.clone());

        if !config.providers.entries.is_empty() {
            let _ = providers_registry
                .sync_declarative_providers(&config.providers.entries)
                .await?;
        }
        let config_store = ConfigStore::new(db.clone(), audit.clone(), redactor.clone());
        let plugins = PluginService::new(PluginServiceDeps {
            db: db.clone(),
            tools_registry: tools_registry.clone(),
            process_manager: process_manager.clone(),
            ssrf: ssrf_policy.clone(),
            secrets: secrets.clone(),
            redactor: redactor.clone(),
            audit: audit.clone(),
            events: events.clone(),
            errors: Some(errors.clone()),
            config: config.plugins.clone(),
            plugins_dir: config.effective_plugins_dir(),
        });
        let _reloaded_plugins = plugins.reload_active_plugins().await?;
        let import_export = ImportExportService::new(
            db.clone(),
            agents.clone(),
            skills_service.clone(),
            config_store.clone(),
            audit.clone(),
            redactor.clone(),
        );

        let fallback_executor = ModelFallbackExecutor::new(
            provider_router.clone(),
            &config.providers,
            usage_tracker.clone(),
            budget_checker.clone(),
        )
        .with_observability(errors.clone(), traces.clone());

        let task_repo = TaskRepository::new(db.clone(), events.clone(), redactor.clone());
        let recovery_summary = if start_daemons {
            let summary = task_repo
                .recover_interrupted_on_startup_with_policy(
                    &config.observability.startup_recovery_policy,
                )
                .await?;
            let recovered = summary.paused_task_ids.len() + summary.auto_resume_task_ids.len();
            if recovered > 0 {
                tracing::warn!(
                    paused_tasks = summary.paused_task_ids.len(),
                    auto_resume_tasks = summary.auto_resume_task_ids.len(),
                    policy = %config.observability.startup_recovery_policy,
                    "K6 startup recovery processed orphaned tasks"
                );
            }
            summary
        } else {
            agent::runtime::task_repo::RecoveryStartupSummary::default()
        };

        let planner = PlannerService::new(task_repo.clone(), fallback_executor.clone());
        let compactor = ContextCompactor::new(
            sessions.clone(),
            history.clone(),
            fallback_executor.clone(),
            memory.clone(),
            redactor.clone(),
            config.runtime.compaction_protected_recent_messages,
        );
        let context = ContextManager::new(
            sessions.clone(),
            history.clone(),
            compactor,
            memory,
            skills,
            workspaces.clone(),
            redactor.clone(),
            config.runtime.clone(),
        );
        let steering = ActiveTaskRegistry::new();

        let multimodal = MultimodalService::new(
            config.multimodal.clone(),
            workspaces.clone(),
            artifacts.clone(),
            fallback_executor.clone(),
            ssrf_policy.clone(),
            redactor.clone(),
            audit.clone(),
            events.clone(),
        );
        register_category_j_tools(&tools_registry, &multimodal);

        let self_learning = SelfLearningEngine::new(
            db.clone(),
            skills_service.clone(),
            config_store.clone(),
            audit.clone(),
        );
        let runtime = AgentRuntimeEngine::new(
            agents.clone(),
            sessions.clone(),
            history.clone(),
            task_repo,
            planner,
            context,
            fallback_executor.clone(),
            tools_registry.clone(),
            tool_executor,
            permissions.clone(),
            approvals.clone(),
            workspaces,
            steering,
            events.clone(),
            redactor.clone(),
            config.runtime.clone(),
        )
        .with_multimodal(multimodal.clone())
        .with_observability(errors.clone(), traces.clone())
        .with_self_learning(self_learning.clone());

        let orchestrator = OrchestratorService::new(
            runtime.clone(),
            audit.clone(),
            usage_tracker.clone(),
            budget_checker.clone(),
        );
        register_multi_agent_tools(&tools_registry, orchestrator.downgrade());

        let goals = GoalService::new(db.clone(), events.clone(), audit.clone(), runtime.clone());
        let batches = BatchService::new(
            db.clone(),
            events.clone(),
            audit.clone(),
            runtime.clone(),
            budget_checker.clone(),
        );
        let workflows =
            WorkflowService::new(db.clone(), events.clone(), audit.clone(), runtime.clone());
        let data_export = DataExportService::new(db.clone(), redactor.clone(), audit.clone());

        let automation = AutomationService::new(
            db.clone(),
            agents.clone(),
            runtime.clone(),
            budget_checker,
            secrets.clone(),
            audit.clone(),
            events.clone(),
            config.automation.clone(),
        )
        .with_workflows(workflows.clone());
        if start_daemons {
            let reconciled_jobs = automation
                .start_background_workers(
                    &events,
                    Duration::from_millis(config.automation.scheduler_poll_interval_ms),
                )
                .await?;
            if reconciled_jobs > 0 {
                tracing::info!(
                    reconciled_jobs = reconciled_jobs,
                    "F7 startup reconciliation updated persisted scheduled jobs"
                );
            }
        }

        let notifications_shutdown = tokio_util::sync::CancellationToken::new();
        let notifications = NotificationService::new(db.clone(), events.clone(), redactor.clone());
        if start_daemons {
            notifications.spawn_event_bridge(notifications_shutdown.clone());
        }

        let channels = ChannelManager::new(ChannelManagerDeps {
            db: db.clone(),
            config: config.channels.clone(),
            secrets: secrets.clone(),
            redactor: redactor.clone(),
            audit: audit.clone(),
            events: events.clone(),
            runtime: runtime.clone(),
            sessions: sessions.clone(),
            agents: agents.clone(),
            approvals: approvals.clone(),
            rate_limiter: rate_limiter.clone(),
        })
        .with_multimodal(multimodal.clone());
        if start_daemons {
            channels.spawn_workers(&notifications);
        }

        // Run K6 auto-resume ONLY after multi-agent tools, automation workers, notifications,
        // and channel bridges are fully wired (`F-07`).
        if start_daemons {
            for tid in &recovery_summary.auto_resume_task_ids {
                if let Err(e) = runtime
                    .resume_task(
                        tid,
                        &format!("cor_k6_autoresume_{}", crate::core::ids::new_id()),
                    )
                    .await
                {
                    tracing::warn!(task_id = %tid, error = %e, "K6 auto-resume skipped safely");
                }
            }
        }

        let state = Arc::new(Self {
            config: config.clone(),
            config_store,
            started_at: Instant::now(),
            db,
            events,
            redactor,
            secrets,
            audit,
            auth,
            permissions,
            approvals,
            agents,
            sessions,
            history,
            memory: memory_service,
            skills: skills_service,
            plugins,
            import_export,
            workspaces_svc,
            checkpoints,
            patches,
            git,
            artifacts,
            tools_registry,
            process_manager,
            ssrf_policy,
            browser_manager,
            mcp_manager,
            execution_logs,
            usage_tracker,
            budget_checker: ComputeBudgetChecker::new(runtime.tasks().db().clone()),
            logs,
            errors,
            traces,
            monitor,
            providers_registry,
            adapter_registry,
            provider_router,
            fallback_executor,
            multimodal,
            runtime,
            orchestrator,
            goals,
            batches,
            workflows,
            self_learning,
            data_export,
            automation,
            notifications,
            channels,
            rate_limiter,
            idempotency: IdempotencyCache::default(),
            notifications_shutdown,
            observability_shutdown: observability_shutdown.clone(),
        });

        if start_daemons {
            crate::storage::spawn_outbox_maintenance(
                state.db.clone(),
                observability_shutdown.clone(),
            );
            // Periodic TTL sweep for expired memories (`F-31`).
            {
                let mem_svc = state.memory.clone();
                let mem_shutdown = observability_shutdown.clone();
                tokio::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(600));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    interval.tick().await; // skip immediate tick at startup
                    let sys_caller = crate::security::CallerContext::owner("system", ["*"]);
                    loop {
                        tokio::select! {
                            _ = mem_shutdown.cancelled() => break,
                            _ = interval.tick() => {
                                let _ = crate::memory::MemoryRuntimePort::purge_expired(&mem_svc, &sys_caller).await;
                            }
                        }
                    }
                });
            }
            spawn_observability_monitor(
                Arc::downgrade(&state),
                observability_shutdown,
                &config.observability,
            );
        }

        Ok(state)
    }

    pub fn router(self: &Arc<Self>) -> Router {
        api::build_router(self.clone())
    }

    /// Synchronously signal all background daemon workers to stop (safe to call from `Drop`).
    pub fn cancel_background_workers(&self) {
        self.channels.shutdown();
        self.notifications_shutdown.cancel();
        self.observability_shutdown.cancel();
        self.automation.shutdown();
    }

    /// Gracefully terminate active runtime tasks, workflows, batches, channels, notifications, observability, automation workers, active child processes, headless browser sessions, and MCP connections (`D4`, `D6`, `D7`, `F1`–`F7`, `H5`–`H8`, `K4`, `K8`).
    pub async fn shutdown_tools(&self) {
        self.runtime.steering().cancel_all().await;
        self.workflows.shutdown_all().await;
        self.batches.shutdown_all().await;
        self.cancel_background_workers();
        self.mcp_manager.shutdown_all().await;
        let _ = self.browser_manager.close_all().await;
        let _ = self.process_manager.kill_all().await;
    }
}

fn spawn_observability_monitor(
    weak_state: std::sync::Weak<AppState>,
    cancel: tokio_util::sync::CancellationToken,
    cfg: &crate::core::config::ObservabilityConfig,
) {
    let sample_secs = cfg.metrics_sample_interval_secs;
    let health_secs = cfg.health_check_interval_secs;
    if sample_secs == 0 && health_secs == 0 {
        return;
    }
    let tick_secs = match (sample_secs, health_secs) {
        (0, h) => h,
        (m, 0) => m,
        (m, h) => m.min(h),
    }
    .max(1);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(tick_secs));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume immediate first tick cleanly so startup does zero synchronous probing work.
        interval.tick().await;
        let mut elapsed_secs = 0u64;
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = interval.tick() => {
                    let Some(st) = weak_state.upgrade() else {
                        break;
                    };
                    if st.db.read_pool().is_closed() {
                        break;
                    }
                    elapsed_secs = elapsed_secs.saturating_add(tick_secs);
                    if sample_secs > 0 && elapsed_secs % sample_secs == 0 {
                        let _ = st
                            .monitor
                            .collect_metrics(
                                &st.db,
                                st.runtime.steering(),
                                &st.process_manager,
                                &st.browser_manager,
                                &st.events,
                            )
                            .await;
                    }
                    if health_secs > 0 && elapsed_secs % health_secs == 0 {
                        let _ = st
                            .monitor
                            .evaluate_health(
                                &st.db,
                                &st.providers_registry,
                                &st.provider_router,
                                &st.mcp_manager,
                                &st.channels,
                                &st.events,
                                false,
                            )
                            .await;
                    }
                }
            }
        }
    });
}
