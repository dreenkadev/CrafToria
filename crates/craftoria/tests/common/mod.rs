#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tempfile::TempDir;
use tokio::net::TcpListener;

use craftoria::agent::CreateAgentInput;
use craftoria::contracts::{
    MemoryContextQuery, MemoryPort, MemoryPortError, MemoryScope, MemorySlice, SessionMemoryNote,
};
use craftoria::core::AppConfig;
use craftoria::core::config::DeploymentMode;
use craftoria::core::types::ProviderType;
use craftoria::providers::{CreateModelInput, CreateProviderInput, MockProviderAdapter};
use craftoria::{AppState, CraftoriaPorts};

/// Configurable in-memory `MemoryPort` test double validating Category A <-> Category B contract.
#[derive(Default, Clone)]
pub struct TestMemoryPort {
    pub slices: Arc<Mutex<Vec<MemorySlice>>>,
    pub queries: Arc<Mutex<Vec<MemoryContextQuery>>>,
    pub notes: Arc<Mutex<Vec<SessionMemoryNote>>>,
    pub fail_reads: Arc<Mutex<bool>>,
}

impl TestMemoryPort {
    pub fn add_slice(&self, slice: MemorySlice) {
        self.slices.lock().expect("slices lock").push(slice);
    }

    pub fn recorded_queries(&self) -> Vec<MemoryContextQuery> {
        self.queries.lock().expect("queries lock").clone()
    }

    pub fn recorded_notes(&self) -> Vec<SessionMemoryNote> {
        self.notes.lock().expect("notes lock").clone()
    }
}

#[async_trait]
impl MemoryPort for TestMemoryPort {
    async fn retrieve_for_context(
        &self,
        query: MemoryContextQuery,
    ) -> Result<Vec<MemorySlice>, MemoryPortError> {
        self.queries
            .lock()
            .expect("queries lock")
            .push(query.clone());
        if *self.fail_reads.lock().expect("fail_reads lock") {
            return Err(MemoryPortError::BackendUnavailable(
                "simulated memory failure".into(),
            ));
        }
        // Intentionally returns matching scopes (and tests can also inject a rogue slice
        // directly to verify ContextManager's defense-in-depth scope filter).
        Ok(self.slices.lock().expect("slices lock").clone())
    }

    async fn record_session_note(&self, note: SessionMemoryNote) -> Result<(), MemoryPortError> {
        self.notes.lock().expect("notes lock").push(note);
        Ok(())
    }
}

pub struct TestHarness {
    pub temp_dir: TempDir,
    pub db_path: PathBuf,
    pub state: Arc<AppState>,
    pub memory_port: Arc<TestMemoryPort>,
    pub token: String,
    pub mocks: HashMap<String, MockProviderAdapter>,
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        self.state.cancel_background_workers();
    }
}

impl TestHarness {
    pub async fn new(require_auth: bool) -> Self {
        let temp_dir = TempDir::new().expect("tempdir");
        let db_path = temp_dir.path().join("craftoria_test.db");
        let memory_port = Arc::new(TestMemoryPort::default());

        let config = test_config(db_path.clone(), require_auth);
        let state = AppState::initialize(
            config,
            CraftoriaPorts {
                memory: Some(memory_port.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("app state init");

        let user_id = state
            .auth
            .ensure_owner_user("owner", "test-password-123")
            .await
            .expect("ensure owner");
        let (token, _, _) = state
            .auth
            .issue_device_session(&user_id, "test-suite", "api_client", 24)
            .await
            .expect("issue token");

        Self {
            temp_dir,
            db_path,
            state,
            memory_port,
            token,
            mocks: HashMap::new(),
        }
    }

    pub async fn reopen(&mut self, require_auth: bool) {
        self.state.db.shutdown().await;
        let config = test_config(self.db_path.clone(), require_auth);
        let state = AppState::initialize(
            config,
            CraftoriaPorts {
                memory: Some(self.memory_port.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("reopen app state");
        self.state = state;
    }

    pub async fn create_workspace(&self, name: &str) -> (String, PathBuf) {
        let dir = self.temp_dir.path().join(format!("ws_{name}"));
        std::fs::create_dir_all(&dir).expect("create workspace dir");
        let id = format!("ws_{}", craftoria::core::new_id());
        let mut tx = self.state.db.begin_write().await.expect("begin write");
        sqlx::query("INSERT INTO workspaces (id, name, root_path) VALUES (?, ?, ?)")
            .bind(&id)
            .bind(name)
            .bind(dir.to_string_lossy().as_ref())
            .execute(&mut *tx)
            .await
            .expect("insert workspace");
        tx.commit().await.expect("commit workspace");
        (id, dir)
    }

    pub async fn register_mock_model(
        &mut self,
        provider_name: &str,
        model_name: &str,
        context_window: u32,
        supports_tools: bool,
        supports_vision: bool,
        supports_streaming: bool,
    ) -> (String, String, MockProviderAdapter) {
        let prov = self
            .state
            .providers_registry
            .create_provider(CreateProviderInput {
                name: provider_name.to_string(),
                provider_type: ProviderType::Custom,
                base_url: Some("https://mock.craftoria.local/v1".to_string()),
                api_key: Some("sk-mock-secret-key-1234567890".to_string()),
                config_json: serde_json::json!({}),
                enabled: true,
            })
            .await
            .expect("create provider");

        let model = self
            .state
            .providers_registry
            .register_model(CreateModelInput {
                provider_id: prov.id.clone(),
                model_name: model_name.to_string(),
                display_name: Some(model_name.to_string()),
                context_window,
                supports_streaming,
                supports_tools,
                supports_vision,
                supports_audio: false,
                input_cost_micro_usd_per_1k: 1000,
                output_cost_micro_usd_per_1k: 2000,
                enabled: true,
            })
            .await
            .expect("register model");

        let mock = MockProviderAdapter::new(ProviderType::Custom);
        self.state
            .adapter_registry
            .register_override(prov.id.clone(), Arc::new(mock.clone()));
        self.mocks.insert(model.id.clone(), mock.clone());
        (prov.id, model.id, mock)
    }

    pub async fn create_agent(
        &self,
        name: &str,
        profile_id: &str,
        workspace_id: Option<&str>,
        preferred_model_id: Option<&str>,
    ) -> String {
        let ag = self
            .state
            .agents
            .create_agent(CreateAgentInput {
                name: name.to_string(),
                role_id: "role_main".to_string(),
                workspace_id: workspace_id.map(str::to_string),
                permission_profile_id: profile_id.to_string(),
                preferred_model_id: preferred_model_id.map(str::to_string),
                config_json: serde_json::json!({}),
            })
            .await
            .expect("create agent");
        ag.id
    }

    pub async fn spawn_http_server(&self) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");
        let router = self.state.router();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        addr
    }
}

pub fn test_config(db_path: PathBuf, require_auth: bool) -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.server.require_auth = require_auth;
    cfg.server.deployment_mode = DeploymentMode::Local;
    cfg.server.allowed_origins = vec![];
    cfg.database.path = db_path;
    cfg.providers.retry_base_delay_ms = 5;
    cfg.providers.retry_max_delay_ms = 20;
    cfg.providers.max_retries = 1;
    cfg.providers.allow_private_endpoints = true;
    cfg.runtime.approval_timeout_secs = 2;
    cfg.runtime.tool_timeout_secs = 5;
    cfg
}

pub async fn wait_for_task_status(
    state: &AppState,
    task_id: &str,
    expected: &[craftoria::core::types::TaskStatus],
) -> craftoria::agent::TaskRecord {
    for _ in 0..200 {
        let task = state
            .runtime
            .tasks()
            .get_task(task_id)
            .await
            .expect("get task")
            .expect("task exists");
        if expected.contains(&task.status) {
            return task;
        }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    let last = state
        .runtime
        .tasks()
        .get_task(task_id)
        .await
        .expect("get task")
        .expect("task exists");
    panic!(
        "timed out waiting for task {} to reach {:?}, stuck in {:?}",
        task_id, expected, last.status
    );
}

#[allow(dead_code)]
pub fn make_project_slice(id: &str, ws_id: &str, content: &str) -> MemorySlice {
    MemorySlice {
        id: id.to_string(),
        scope: MemoryScope::Project {
            workspace_id: ws_id.to_string(),
        },
        content: content.to_string(),
        tags: vec![],
        provenance_untrusted: false,
        updated_at: "2026-11-26T00:00:00Z".to_string(),
    }
}
