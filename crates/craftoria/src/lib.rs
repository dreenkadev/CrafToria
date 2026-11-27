pub mod agent;
pub mod api;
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

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;

use crate::agent::context::{ContextCompactor, ContextManager};
use crate::agent::history::{ConversationHistoryService, MessageRepository};
use crate::agent::runtime::{
    ActiveTaskRegistry, AgentRuntimeEngine, PlannerService, TaskRepository,
};
use crate::agent::session::{SessionRepository, SessionService};
use crate::agent::AgentRepository;
use crate::api::extractors::IdempotencyCache;
use crate::contracts::{
    MemoryPort, SkillPort, SqliteWorkspacePort, WorkspacePort,
};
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
use crate::tools::{ToolExecutor, ToolRegistry, register_builtin_tools};

/// Shared modular-monolith application state holding all Category A, B, and C services and ports.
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
    pub tools_registry: ToolRegistry,
    pub providers_registry: ProviderRegistry,
    pub adapter_registry: AdapterRegistry,
    pub provider_router: ProviderRouter,
    pub fallback_executor: ModelFallbackExecutor,
    pub runtime: AgentRuntimeEngine,
    pub idempotency: IdempotencyCache,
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
        let auth = AuthService::new(db.clone(), audit.clone());
        let permissions = PermissionEvaluator::new(db.clone());
        let approvals = ApprovalService::new(
            db.clone(),
            events.clone(),
            audit.clone(),
            redactor.clone(),
        );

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
        let agents = AgentRepository::new(db.clone());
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
        let skills: Arc<dyn SkillPort> = ports
            .skills
            .unwrap_or_else(|| Arc::new(SkillPortAdapter::new(skills_service.clone())));
        let workspaces: Arc<dyn WorkspacePort> = ports
            .workspaces
            .unwrap_or_else(|| Arc::new(SqliteWorkspacePort::new(db.clone())));

        let session_repo = SessionRepository::new(db.clone());
        let sessions = SessionService::new(session_repo, events.clone(), redactor.clone());
        let msg_repo = MessageRepository::new(db.clone());
        let history = ConversationHistoryService::new(msg_repo, events.clone(), redactor.clone());

        let tools_registry = ToolRegistry::new(db.clone(), permissions.clone());
        register_builtin_tools(&tools_registry);
        register_skill_tools(&tools_registry, skills_service.clone());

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
        );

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
            usage_tracker,
            budget_checker,
        );

        let task_repo = TaskRepository::new(db.clone(), events.clone(), redactor.clone());
        let recovered = task_repo.recover_interrupted_on_startup().await?;
        if recovered > 0 {
            tracing::info!(recovered_tasks = recovered, "K6 startup recovery paused orphaned tasks");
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
            tools_registry,
            providers_registry,
            adapter_registry,
            provider_router,
            fallback_executor,
            runtime,
            idempotency: IdempotencyCache::default(),
        }))
    }

    pub fn router(self: &Arc<Self>) -> Router {
        api::build_router(self.clone())
    }
}
