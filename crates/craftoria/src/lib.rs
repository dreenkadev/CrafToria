pub mod agent;
pub mod api;
pub mod automation;
pub mod channels;
pub mod contracts;
pub mod core;
pub mod events;
pub mod memory;
pub mod observability;
pub mod providers;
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
use crate::agent::{AgentRepository, OrchestratorService, register_multi_agent_tools};
use crate::api::extractors::IdempotencyCache;
use crate::api::rate_limit::GatewayRateLimiter;
use crate::automation::AutomationService;
use crate::channels::{ChannelManager, ChannelManagerDeps, NotificationService};
use crate::contracts::{MemoryPort, SkillPort, SqliteWorkspacePort, WorkspacePort};
use crate::core::{AppConfig, Result};
use crate::events::EventBus;
use crate::memory::{MemoryPortAdapter, MemoryService, MemoryServiceConfig};
use crate::observability::{ComputeBudgetChecker, UsageTracker};
use crate::providers::adapters::AdapterRegistry;
use crate::providers::{ModelFallbackExecutor, ProviderRegistry, ProviderRouter};
use crate::security::{
    ApprovalService, AuditLogger, AuthService, InMemorySecretStore, PermissionEvaluator,
    SecretRedactor, SecretStore,
};
use crate::skills::{SkillPortAdapter, SkillService, register_skill_tools};
use crate::storage::{Database, SqliteStorage};
use crate::tools::{
    BrowserManager, ExecutionLogService, McpManager, ProcessManager, SsrfPolicy, ToolExecutor,
    ToolRegistry, register_category_d_tools, register_category_g_tools,
    reload_persisted_custom_tools,
};
use crate::workspace::{
    ArtifactService, CheckpointService, GitService, PatchService, WorkspaceService,
};

/// Shared modular-monolith application state holding all Category A–G services and ports.
pub struct AppState {
    pub config: AppConfig,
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
    pub providers_registry: ProviderRegistry,
    pub adapter_registry: AdapterRegistry,
    pub provider_router: ProviderRouter,
    pub fallback_executor: ModelFallbackExecutor,
    pub runtime: AgentRuntimeEngine,
    pub orchestrator: OrchestratorService,
    pub automation: AutomationService,
    pub notifications: NotificationService,
    pub channels: ChannelManager,
    pub rate_limiter: GatewayRateLimiter,
    pub idempotency: IdempotencyCache,
    notifications_shutdown: tokio_util::sync::CancellationToken,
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
        let db = Database::connect(&config.database).await?;
        let events = EventBus::new(config.runtime.event_bus_capacity);
        let redactor = SecretRedactor::new();

        let secrets: Arc<dyn SecretStore> = ports
            .secrets
            .unwrap_or_else(|| Arc::new(InMemorySecretStore::new(db.clone(), redactor.clone())));
        let audit = AuditLogger::new(db.clone(), redactor.clone());
        let auth = AuthService::new(db.clone(), audit.clone()).with_events(events.clone());
        let rate_limiter = GatewayRateLimiter::default();
        let permissions = PermissionEvaluator::new(db.clone());
        let approvals =
            ApprovalService::new(db.clone(), events.clone(), audit.clone(), redactor.clone());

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
        );
        let browser_manager = BrowserManager::new(
            db.clone(),
            ssrf_policy.clone(),
            config.tools.browser_driver_url.clone(),
            config.tools.browser_binary.clone(),
            Some(config.effective_artifacts_dir()),
        );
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
        let _ = mcp_manager.connect_enabled_servers().await;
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
        let fallback_executor = ModelFallbackExecutor::new(
            provider_router.clone(),
            &config.providers,
            usage_tracker.clone(),
            budget_checker.clone(),
        );

        let task_repo = TaskRepository::new(db.clone(), events.clone(), redactor.clone());
        let recovered = task_repo.recover_interrupted_on_startup().await?;
        if recovered > 0 {
            tracing::info!(
                recovered_tasks = recovered,
                "K6 startup recovery paused orphaned tasks"
            );
        }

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
        );

        let orchestrator = OrchestratorService::new(
            runtime.clone(),
            audit.clone(),
            usage_tracker,
            budget_checker.clone(),
        );
        register_multi_agent_tools(&tools_registry, orchestrator.downgrade());

        let automation = AutomationService::new(
            db.clone(),
            agents.clone(),
            runtime.clone(),
            budget_checker,
            secrets.clone(),
            audit.clone(),
            events.clone(),
            config.automation.clone(),
        );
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

        let notifications_shutdown = tokio_util::sync::CancellationToken::new();
        let notifications = NotificationService::new(db.clone(), events.clone(), redactor.clone());
        notifications.spawn_event_bridge(notifications_shutdown.clone());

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
        });
        channels.spawn_workers(&notifications);

        Ok(Arc::new(Self {
            config,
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
            providers_registry,
            adapter_registry,
            provider_router,
            fallback_executor,
            runtime,
            orchestrator,
            automation,
            notifications,
            channels,
            rate_limiter,
            idempotency: IdempotencyCache::default(),
            notifications_shutdown,
        }))
    }

    pub fn router(self: &Arc<Self>) -> Router {
        api::build_router(self.clone())
    }

    /// Gracefully terminate channels, notifications, automation workers, active child processes, headless browser sessions, and MCP connections (`D4`, `D6`, `D7`, `F1`–`F7`, `H5`–`H8`).
    pub async fn shutdown_tools(&self) {
        self.channels.shutdown();
        self.notifications_shutdown.cancel();
        self.automation.shutdown();
        self.mcp_manager.shutdown_all().await;
        let _ = self.browser_manager.close_all().await;
        let _ = self.process_manager.kill_all().await;
    }
}
