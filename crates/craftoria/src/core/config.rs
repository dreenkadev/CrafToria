use std::collections::HashMap;
use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::ProviderType;

/// Top-level Craftoria configuration (`L5`).
/// Precedence: Compiled Defaults < TOML file < `CRAFTORIA_*` Env Vars < CLI Flags.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub runtime: RuntimeConfig,
    pub providers: ProvidersConfig,
    #[serde(default)]
    pub tools: ToolsConfig,
    #[serde(default)]
    pub skills: SkillsConfig,
    #[serde(default)]
    pub automation: AutomationConfig,
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    #[serde(default)]
    pub channels: ChannelsConfig,
    #[serde(default)]
    pub secrets: SecretsConfig,
    #[serde(default)]
    pub multimodal: MultimodalConfig,
    #[serde(default)]
    pub observability: ObservabilityConfig,
    #[serde(default)]
    pub plugins: PluginsConfig,
}

/// Configuration for Category L (`L1`: Plugin System & Sandbox Bounds).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsConfig {
    pub root_dir: Option<PathBuf>,
    pub default_timeout_secs: u64,
    pub max_output_bytes: usize,
    pub max_memory_bytes: Option<u64>,
    pub allow_subprocess_plugins: bool,
    pub allow_http_plugins: bool,
}

impl Default for PluginsConfig {
    fn default() -> Self {
        Self {
            root_dir: None,
            default_timeout_secs: 30,
            max_output_bytes: 1024 * 1024,
            max_memory_bytes: None,
            allow_subprocess_plugins: true,
            allow_http_plugins: true,
        }
    }
}

/// Declarative model capability entry inside `L5` provider config (`FR-L2-002`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclarativeModelConfig {
    pub model_name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default = "default_context_window")]
    pub context_window: u32,
    #[serde(default = "default_true_flag")]
    pub supports_streaming: bool,
    #[serde(default = "default_true_flag")]
    pub supports_tools: bool,
    #[serde(default)]
    pub supports_vision: bool,
    #[serde(default)]
    pub supports_audio: bool,
    #[serde(default)]
    pub supports_image_generation: bool,
    #[serde(default)]
    pub supports_stt: bool,
    #[serde(default)]
    pub supports_tts: bool,
    #[serde(default)]
    pub input_cost_micro_usd_per_1k: i64,
    #[serde(default)]
    pub output_cost_micro_usd_per_1k: i64,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
}

fn default_context_window() -> u32 {
    128_000
}

fn default_true_flag() -> bool {
    true
}

/// Declarative provider entry inside `L5` config (`FR-L2-002`).
/// Uses `secret_ref_name` or `api_key_env` rather than plaintext keys (`I4`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclarativeProviderConfig {
    pub name: String,
    pub provider_type: ProviderType,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub secret_ref_name: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub auth_prefix: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
    #[serde(default)]
    pub models: Vec<DeclarativeModelConfig>,
}

/// Configuration for Category K (`K1`–`K9`: Tracing, structured logs, error tracking, metrics & recovery).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ObservabilityConfig {
    pub log_level: String,
    pub json_logs: bool,
    pub log_file_path: Option<PathBuf>,
    pub log_buffer_capacity: usize,
    pub persist_logs_to_db: bool,
    pub log_persist_min_level: String,
    pub metrics_sample_interval_secs: u64,
    pub health_check_interval_secs: u64,
    /// Startup task crash recovery policy (`K6`, `FR-K6-002`): `"pause"` or `"auto_resume_safe"`.
    pub startup_recovery_policy: String,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            log_level: "craftoria=info,tower_http=info,sqlx=warn".to_string(),
            json_logs: false,
            log_file_path: None,
            log_buffer_capacity: 2000,
            persist_logs_to_db: true,
            log_persist_min_level: "warn".to_string(),
            metrics_sample_interval_secs: 15,
            health_check_interval_secs: 30,
            startup_recovery_policy: "pause".to_string(),
        }
    }
}

/// Configuration for Category J (`J1`–`J7`: Multimodal images, audio, STT/TTS, and document bounds).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MultimodalConfig {
    pub max_image_bytes: usize,
    pub max_image_dimension: u32,
    pub max_audio_bytes: usize,
    pub max_audio_duration_secs: u64,
    pub max_document_bytes: usize,
    pub max_document_pages: usize,
    pub max_document_extracted_chars: usize,
    pub max_archive_uncompressed_bytes: usize,
    pub max_tts_input_chars: usize,
    pub default_tts_voice: String,
    pub default_tts_format: String,
    pub default_image_size: String,
}

impl Default for MultimodalConfig {
    fn default() -> Self {
        Self {
            max_image_bytes: 10 * 1024 * 1024,
            max_image_dimension: 8192,
            max_audio_bytes: 25 * 1024 * 1024,
            max_audio_duration_secs: 1800,
            max_document_bytes: 10 * 1024 * 1024,
            max_document_pages: 200,
            max_document_extracted_chars: 200_000,
            max_archive_uncompressed_bytes: 20 * 1024 * 1024,
            max_tts_input_chars: 16_000,
            default_tts_voice: "alloy".to_string(),
            default_tts_format: "mp3".to_string(),
            default_image_size: "1024x1024".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub vault_path: Option<PathBuf>,
    pub master_key_path: Option<PathBuf>,
    pub master_key_env: String,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            vault_path: None,
            master_key_path: None,
            master_key_env: "CRAFTORIA_MASTER_KEY".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub allow_private_network: bool,
    pub max_concurrent_processes: usize,
    pub max_process_memory_bytes: Option<u64>,
    pub max_process_cpu_secs: Option<u64>,
    pub sandbox_strict: bool,
    pub web_fetch_max_bytes: usize,
    pub web_timeout_secs: u64,
    pub search_provider: String,
    pub search_endpoint: Option<String>,
    pub browser_driver_url: Option<String>,
    pub browser_binary: Option<String>,
    pub artifacts_dir: Option<PathBuf>,
    pub mcp_request_timeout_secs: u64,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            allow_private_network: false,
            max_concurrent_processes: 4,
            max_process_memory_bytes: None,
            max_process_cpu_secs: None,
            sandbox_strict: false,
            web_fetch_max_bytes: 2 * 1024 * 1024,
            web_timeout_secs: 30,
            search_provider: "duckduckgo".to_string(),
            search_endpoint: None,
            browser_driver_url: None,
            browser_binary: None,
            artifacts_dir: None,
            mcp_request_timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub deployment_mode: DeploymentMode,
    pub require_auth: bool,
    pub allowed_origins: Vec<String>,
    pub max_request_body_bytes: usize,
    #[serde(default)]
    pub web_dir: Option<PathBuf>,
    #[serde(default = "default_login_rate_limit_per_min")]
    pub login_rate_limit_per_min: u32,
    #[serde(default = "default_login_rate_limit_burst")]
    pub login_rate_limit_burst: u32,
    #[serde(default = "default_api_rate_limit_per_min")]
    pub api_rate_limit_per_min: u32,
    #[serde(default = "default_api_rate_limit_burst")]
    pub api_rate_limit_burst: u32,
    #[serde(default = "default_session_ttl_hours")]
    pub session_ttl_hours: i64,
    #[serde(default = "default_pairing_code_ttl_secs")]
    pub pairing_code_ttl_secs: u64,
    /// Explicit reverse-proxy IPs allowed to supply `X-Forwarded-For` / `X-Forwarded-Proto` (`F-14`, `F-35`).
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
}

fn default_login_rate_limit_per_min() -> u32 {
    12
}
fn default_login_rate_limit_burst() -> u32 {
    6
}
fn default_api_rate_limit_per_min() -> u32 {
    600
}
fn default_api_rate_limit_burst() -> u32 {
    120
}
fn default_session_ttl_hours() -> i64 {
    24 * 7
}
fn default_pairing_code_ttl_secs() -> u64 {
    300
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub path: PathBuf,
    pub read_pool_max_connections: u32,
    pub busy_timeout_ms: u64,
    pub write_queue_capacity: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeConfig {
    pub max_reasoning_iterations: u32,
    pub hard_max_reasoning_iterations: u32,
    pub compaction_threshold_ratio: f64,
    pub compaction_protected_recent_messages: usize,
    pub default_max_output_tokens: u32,
    pub approval_timeout_secs: u64,
    pub tool_output_cap_bytes: usize,
    pub tool_timeout_secs: u64,
    pub event_bus_capacity: usize,
    pub max_concurrent_tasks: usize,
    pub max_concurrent_subagents: usize,
    pub max_delegation_depth: u32,
    pub subagent_timeout_secs: u64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_reasoning_iterations: 25,
            hard_max_reasoning_iterations: 100,
            compaction_threshold_ratio: 0.75,
            compaction_protected_recent_messages: 4,
            default_max_output_tokens: 4096,
            approval_timeout_secs: 300,
            tool_output_cap_bytes: 1024 * 1024,
            tool_timeout_secs: 60,
            event_bus_capacity: 1024,
            max_concurrent_tasks: 4,
            max_concurrent_subagents: 4,
            max_delegation_depth: 3,
            subagent_timeout_secs: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProvidersConfig {
    pub default_timeout_secs: u64,
    pub max_retries: u32,
    pub retry_base_delay_ms: u64,
    pub retry_max_delay_ms: u64,
    pub max_fallback_hops: usize,
    pub allow_private_endpoints: bool,
    #[serde(default)]
    pub entries: Vec<DeclarativeProviderConfig>,
}

impl Default for ProvidersConfig {
    fn default() -> Self {
        Self {
            default_timeout_secs: 60,
            max_retries: 2,
            retry_base_delay_ms: 250,
            retry_max_delay_ms: 5000,
            max_fallback_hops: 3,
            allow_private_endpoints: false,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    pub root_dir: Option<PathBuf>,
    pub tier1_max_description_chars: usize,
    pub max_active_skills_per_session: usize,
    pub max_skill_file_bytes: usize,
    pub max_resource_bytes: usize,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        Self {
            root_dir: None,
            tier1_max_description_chars: 240,
            max_active_skills_per_session: 4,
            max_skill_file_bytes: 262_144,
            max_resource_bytes: 65_536,
        }
    }
}

/// Configuration for Category F (`F1`–`F9`: Automation, Scheduling, Hooks, Webhooks, Heartbeat, Retry).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomationConfig {
    pub scheduler_poll_interval_ms: u64,
    pub misfire_grace_secs: u64,
    pub default_hook_max_depth: u32,
    pub webhook_rate_limit_per_min: u32,
    pub webhook_rate_limit_burst: u32,
    pub webhook_max_payload_bytes: usize,
    pub webhook_replay_window_secs: u64,
    pub heartbeat_default_interval_sec: u64,
    pub retry_max_attempts: u32,
    pub retry_base_delay_ms: u64,
    pub retry_max_delay_ms: u64,
    pub retry_jitter_ratio: f64,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            scheduler_poll_interval_ms: 500,
            misfire_grace_secs: 60,
            default_hook_max_depth: 3,
            webhook_rate_limit_per_min: 60,
            webhook_rate_limit_burst: 10,
            webhook_max_payload_bytes: 1024 * 1024,
            webhook_replay_window_secs: 300,
            heartbeat_default_interval_sec: 300,
            retry_max_attempts: 3,
            retry_base_delay_ms: 250,
            retry_max_delay_ms: 5000,
            retry_jitter_ratio: 0.2,
        }
    }
}

/// Configuration for Category G (`G1`–`G8`: Workspace, Checkpoints, Artifacts).
/// Checkpoint retention (`checkpoint_retention_max_per_workspace`) defaults to `None`
/// (explicitly documented as `OPEN DECISION` in `CRAFTORIA-FEATURE-SPECIFICATIONS.md` `G7`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub checkpoints_dir: Option<PathBuf>,
    pub max_file_read_bytes: usize,
    pub checkpoint_retention_max_per_workspace: Option<usize>,
    pub git_timeout_secs: u64,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self {
            checkpoints_dir: None,
            max_file_read_bytes: 2 * 1024 * 1024,
            checkpoint_retention_max_per_workspace: None,
            git_timeout_secs: 30,
        }
    }
}

/// Configuration for Category H (`H5`–`H9`: External Channels, Gateway Ingress & Polling).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelsConfig {
    pub webhook_rate_limit_per_min: u32,
    pub webhook_rate_limit_burst: u32,
    pub max_webhook_payload_bytes: usize,
    pub http_timeout_secs: u64,
    pub polling_interval_ms: u64,
    pub telegram_api_base_url: String,
    pub discord_api_base_url: String,
    pub discord_gateway_url: String,
    pub whatsapp_api_base_url: String,
    pub allow_private_endpoints: bool,
}

impl Default for ChannelsConfig {
    fn default() -> Self {
        Self {
            webhook_rate_limit_per_min: 60,
            webhook_rate_limit_burst: 15,
            max_webhook_payload_bytes: 1024 * 1024,
            http_timeout_secs: 20,
            polling_interval_ms: 1500,
            telegram_api_base_url: "https://api.telegram.org".to_string(),
            discord_api_base_url: "https://discord.com/api/v10".to_string(),
            discord_gateway_url: "wss://gateway.discord.gg/?v=10&encoding=json".to_string(),
            whatsapp_api_base_url: "https://graph.facebook.com/v21.0".to_string(),
            allow_private_endpoints: false,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server: ServerConfig {
                host: "127.0.0.1".to_string(),
                port: 8420,
                deployment_mode: DeploymentMode::Local,
                require_auth: true,
                allowed_origins: vec![
                    "http://127.0.0.1:5173".to_string(),
                    "http://localhost:5173".to_string(),
                    "http://127.0.0.1:8420".to_string(),
                    "http://localhost:8420".to_string(),
                ],
                max_request_body_bytes: 2 * 1024 * 1024,
                web_dir: None,
                login_rate_limit_per_min: default_login_rate_limit_per_min(),
                login_rate_limit_burst: default_login_rate_limit_burst(),
                api_rate_limit_per_min: default_api_rate_limit_per_min(),
                api_rate_limit_burst: default_api_rate_limit_burst(),
                session_ttl_hours: default_session_ttl_hours(),
                pairing_code_ttl_secs: default_pairing_code_ttl_secs(),
                trusted_proxies: Vec::new(),
            },
            database: DatabaseConfig {
                path: PathBuf::from("data/craftoria.db"),
                read_pool_max_connections: 8,
                busy_timeout_ms: 5000,
                write_queue_capacity: 256,
            },
            runtime: RuntimeConfig::default(),
            providers: ProvidersConfig::default(),
            tools: ToolsConfig::default(),
            skills: SkillsConfig::default(),
            automation: AutomationConfig::default(),
            workspace: WorkspaceConfig::default(),
            channels: ChannelsConfig::default(),
            secrets: SecretsConfig::default(),
            multimodal: MultimodalConfig::default(),
            observability: ObservabilityConfig::default(),
            plugins: PluginsConfig::default(),
        }
    }
}

impl AppConfig {
    /// Load configuration using Figment precedence:
    /// Compiled defaults < Optional TOML file < `CRAFTORIA_*` environment variables.
    pub fn load(config_path: Option<&Path>) -> Result<Self> {
        let mut figment = Figment::from(Serialized::defaults(Self::default()));

        if let Some(path) = config_path {
            if !path.exists() {
                return Err(CraftoriaError::Config(format!(
                    "configuration file not found: {}",
                    path.display()
                )));
            }
            figment = figment.merge(Toml::file(path));
        } else {
            let default_toml = Path::new("config/craftoria.default.toml");
            if default_toml.exists() {
                figment = figment.merge(Toml::file(default_toml));
            }
        }

        figment = figment.merge(Env::prefixed("CRAFTORIA_").split("__"));

        let mut cfg: Self = figment.extract().map_err(|e| {
            let source_hint = config_path
                .map(|p| format!(" (config file '{}')", p.display()))
                .unwrap_or_default();
            CraftoriaError::Config(format!(
                "invalid configuration{source_hint}: {}",
                format_figment_error(&e)
            ))
        })?;

        // Security invariant (SECURITY-ARCHITECTURE Section 10.1):
        // Binding to non-loopback or running in cloud mode always enforces authentication.
        if cfg.server.deployment_mode == DeploymentMode::Cloud
            || !is_loopback_host(&cfg.server.host)
        {
            cfg.server.require_auth = true;
        }

        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if (self.server.deployment_mode == DeploymentMode::Cloud
            || !is_loopback_host(&self.server.host))
            && !self.server.require_auth
        {
            return Err(CraftoriaError::Config(
                "authentication (server.require_auth=true) is mandatory for non-loopback binds or cloud deployments"
                    .into(),
            ));
        }
        if self.server.port == 0 {
            return Err(CraftoriaError::Config("server.port must be > 0".into()));
        }
        if self.database.read_pool_max_connections == 0 {
            return Err(CraftoriaError::Config(
                "database.read_pool_max_connections must be >= 1".into(),
            ));
        }
        if self.database.write_queue_capacity == 0 {
            return Err(CraftoriaError::Config(
                "database.write_queue_capacity must be >= 1".into(),
            ));
        }
        if self.runtime.max_reasoning_iterations == 0
            || self.runtime.max_reasoning_iterations > self.runtime.hard_max_reasoning_iterations
        {
            return Err(CraftoriaError::Config(
                "runtime.max_reasoning_iterations must be between 1 and hard_max_reasoning_iterations"
                    .into(),
            ));
        }
        if !(0.1..=0.95).contains(&self.runtime.compaction_threshold_ratio) {
            return Err(CraftoriaError::Config(
                "runtime.compaction_threshold_ratio must be in 0.1..=0.95".into(),
            ));
        }
        if self.runtime.event_bus_capacity == 0 {
            return Err(CraftoriaError::Config(
                "runtime.event_bus_capacity must be >= 1".into(),
            ));
        }
        if self.runtime.max_concurrent_tasks == 0 {
            return Err(CraftoriaError::Config(
                "runtime.max_concurrent_tasks must be >= 1".into(),
            ));
        }
        if self.runtime.max_concurrent_subagents == 0 {
            return Err(CraftoriaError::Config(
                "runtime.max_concurrent_subagents must be >= 1".into(),
            ));
        }
        if self.runtime.max_delegation_depth == 0 {
            return Err(CraftoriaError::Config(
                "runtime.max_delegation_depth must be >= 1".into(),
            ));
        }
        if self.runtime.subagent_timeout_secs == 0 {
            return Err(CraftoriaError::Config(
                "runtime.subagent_timeout_secs must be >= 1".into(),
            ));
        }
        if self.tools.max_concurrent_processes == 0 {
            return Err(CraftoriaError::Config(
                "tools.max_concurrent_processes must be >= 1".into(),
            ));
        }
        if self.tools.web_fetch_max_bytes == 0 {
            return Err(CraftoriaError::Config(
                "tools.web_fetch_max_bytes must be >= 1".into(),
            ));
        }
        if self.skills.tier1_max_description_chars == 0 {
            return Err(CraftoriaError::Config(
                "skills.tier1_max_description_chars must be >= 1".into(),
            ));
        }
        if self.skills.max_active_skills_per_session == 0 {
            return Err(CraftoriaError::Config(
                "skills.max_active_skills_per_session must be >= 1".into(),
            ));
        }
        if self.skills.max_skill_file_bytes < 1024 {
            return Err(CraftoriaError::Config(
                "skills.max_skill_file_bytes must be >= 1024".into(),
            ));
        }
        if self.skills.max_resource_bytes < 1024 {
            return Err(CraftoriaError::Config(
                "skills.max_resource_bytes must be >= 1024".into(),
            ));
        }
        if self.automation.scheduler_poll_interval_ms == 0 {
            return Err(CraftoriaError::Config(
                "automation.scheduler_poll_interval_ms must be >= 1".into(),
            ));
        }
        if self.automation.default_hook_max_depth == 0 {
            return Err(CraftoriaError::Config(
                "automation.default_hook_max_depth must be >= 1".into(),
            ));
        }
        if self.automation.webhook_rate_limit_per_min == 0 {
            return Err(CraftoriaError::Config(
                "automation.webhook_rate_limit_per_min must be >= 1".into(),
            ));
        }
        if self.automation.webhook_rate_limit_burst == 0 {
            return Err(CraftoriaError::Config(
                "automation.webhook_rate_limit_burst must be >= 1".into(),
            ));
        }
        if self.automation.webhook_max_payload_bytes < 256 {
            return Err(CraftoriaError::Config(
                "automation.webhook_max_payload_bytes must be >= 256".into(),
            ));
        }
        if self.automation.heartbeat_default_interval_sec == 0 {
            return Err(CraftoriaError::Config(
                "automation.heartbeat_default_interval_sec must be >= 1".into(),
            ));
        }
        if self.automation.retry_max_attempts == 0 {
            return Err(CraftoriaError::Config(
                "automation.retry_max_attempts must be >= 1".into(),
            ));
        }
        if !(0.0..=1.0).contains(&self.automation.retry_jitter_ratio) {
            return Err(CraftoriaError::Config(
                "automation.retry_jitter_ratio must be in 0.0..=1.0".into(),
            ));
        }
        if self.workspace.max_file_read_bytes == 0 {
            return Err(CraftoriaError::Config(
                "workspace.max_file_read_bytes must be >= 1".into(),
            ));
        }
        if self.workspace.git_timeout_secs == 0 {
            return Err(CraftoriaError::Config(
                "workspace.git_timeout_secs must be >= 1".into(),
            ));
        }
        if self.server.login_rate_limit_per_min == 0 || self.server.login_rate_limit_burst == 0 {
            return Err(CraftoriaError::Config(
                "server.login_rate_limit_per_min and login_rate_limit_burst must be >= 1".into(),
            ));
        }
        if self.server.api_rate_limit_per_min == 0 || self.server.api_rate_limit_burst == 0 {
            return Err(CraftoriaError::Config(
                "server.api_rate_limit_per_min and api_rate_limit_burst must be >= 1".into(),
            ));
        }
        if self.server.session_ttl_hours <= 0 {
            return Err(CraftoriaError::Config(
                "server.session_ttl_hours must be >= 1".into(),
            ));
        }
        if self.server.pairing_code_ttl_secs == 0 {
            return Err(CraftoriaError::Config(
                "server.pairing_code_ttl_secs must be >= 1".into(),
            ));
        }
        if self.channels.webhook_rate_limit_per_min == 0
            || self.channels.webhook_rate_limit_burst == 0
        {
            return Err(CraftoriaError::Config(
                "channels.webhook_rate_limit_per_min and webhook_rate_limit_burst must be >= 1"
                    .into(),
            ));
        }
        if self.channels.max_webhook_payload_bytes < 256 {
            return Err(CraftoriaError::Config(
                "channels.max_webhook_payload_bytes must be >= 256".into(),
            ));
        }
        if self.channels.http_timeout_secs == 0 || self.channels.polling_interval_ms == 0 {
            return Err(CraftoriaError::Config(
                "channels.http_timeout_secs and polling_interval_ms must be >= 1".into(),
            ));
        }
        if self.multimodal.max_image_bytes < 1024
            || self.multimodal.max_image_dimension < 64
            || self.multimodal.max_audio_bytes < 1024
            || self.multimodal.max_audio_duration_secs == 0
            || self.multimodal.max_document_bytes < 256
            || self.multimodal.max_document_pages == 0
            || self.multimodal.max_document_extracted_chars < 64
            || self.multimodal.max_archive_uncompressed_bytes < 4096
            || self.multimodal.max_tts_input_chars < 16
        {
            return Err(CraftoriaError::Config(
                "multimodal bounds must meet minimum positive thresholds".into(),
            ));
        }
        if !matches!(
            self.multimodal
                .default_tts_format
                .to_ascii_lowercase()
                .as_str(),
            "mp3" | "wav" | "ogg"
        ) {
            return Err(CraftoriaError::Config(
                "multimodal.default_tts_format must be one of 'mp3', 'wav', or 'ogg'".into(),
            ));
        }
        if self.observability.log_buffer_capacity < 50 {
            return Err(CraftoriaError::Config(
                "observability.log_buffer_capacity must be >= 50".into(),
            ));
        }
        if !matches!(
            self.observability
                .log_persist_min_level
                .to_ascii_lowercase()
                .as_str(),
            "trace" | "debug" | "info" | "warn" | "error"
        ) {
            return Err(CraftoriaError::Config(
                "observability.log_persist_min_level must be one of 'trace', 'debug', 'info', 'warn', or 'error'"
                    .into(),
            ));
        }
        if !matches!(
            self.observability
                .startup_recovery_policy
                .to_ascii_lowercase()
                .as_str(),
            "pause" | "auto_resume_safe"
        ) {
            return Err(CraftoriaError::Config(
                "observability.startup_recovery_policy must be one of 'pause' or 'auto_resume_safe'"
                    .into(),
            ));
        }
        if self.plugins.default_timeout_secs == 0 || self.plugins.max_output_bytes < 1024 {
            return Err(CraftoriaError::Config(
                "plugins.default_timeout_secs must be >= 1 and plugins.max_output_bytes >= 1024"
                    .into(),
            ));
        }
        for (idx, entry) in self.providers.entries.iter().enumerate() {
            if entry.name.trim().is_empty() {
                return Err(CraftoriaError::Config(format!(
                    "providers.entries[{idx}].name must be non-empty"
                )));
            }
            for header_name in entry.headers.keys() {
                let lower = header_name.to_ascii_lowercase();
                if lower == "authorization" || lower == "x-api-key" {
                    return Err(CraftoriaError::Config(format!(
                        "providers.entries[{idx}].headers must not embed plaintext credentials ('{header_name}'); use secret_ref_name or api_key_env (I4)"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Resolve managed filesystem root for `L1` plugins (`effective_plugins_dir`).
    pub fn effective_plugins_dir(&self) -> PathBuf {
        self.resolve_managed_dir(self.plugins.root_dir.as_deref(), "plugins")
    }

    /// Resolve optional Web UI static directory (`H1`) if configured or present on disk.
    pub fn effective_web_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.server.web_dir {
            return Some(dir.clone());
        }
        let default = PathBuf::from("apps/web/dist");
        if default.is_dir() {
            Some(default)
        } else {
            None
        }
    }

    /// Resolve the managed filesystem root for `SKILL.md` directories (`C5`).
    pub fn effective_skills_dir(&self) -> PathBuf {
        self.resolve_managed_dir(self.skills.root_dir.as_deref(), "skills")
    }

    /// Resolve the managed filesystem root for `G5` Artifact Storage (`Section 5.3`).
    pub fn effective_artifacts_dir(&self) -> PathBuf {
        self.resolve_managed_dir(self.tools.artifacts_dir.as_deref(), "artifacts")
    }

    /// Resolve the managed filesystem root for `G7` checkpoint snapshots.
    pub fn effective_checkpoints_dir(&self) -> PathBuf {
        self.resolve_managed_dir(self.workspace.checkpoints_dir.as_deref(), "checkpoints")
    }

    /// Resolve encrypted secret vault file path (`I4`), kept separate from SQLite & ordinary backups.
    pub fn effective_vault_path(&self) -> PathBuf {
        if let Some(p) = &self.secrets.vault_path {
            return p.clone();
        }
        self.resolve_db_sibling("secrets.vault")
    }

    /// Resolve master key file path (`I4`) when `CRAFTORIA_MASTER_KEY` env var is not used.
    pub fn effective_master_key_path(&self) -> PathBuf {
        if let Some(p) = &self.secrets.master_key_path {
            return p.clone();
        }
        self.resolve_db_sibling("secrets.master.key")
    }

    fn resolve_db_sibling(&self, filename: &str) -> PathBuf {
        match self.database.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(filename),
            _ => PathBuf::from(filename),
        }
    }

    fn resolve_managed_dir(&self, explicit: Option<&Path>, default_leaf: &str) -> PathBuf {
        if let Some(dir) = explicit {
            return dir.to_path_buf();
        }
        match self.database.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                if parent.file_name().and_then(|n| n.to_str()) == Some("data") {
                    match parent.parent() {
                        Some(grand) if !grand.as_os_str().is_empty() => grand.join(default_leaf),
                        _ => PathBuf::from(default_leaf),
                    }
                } else {
                    parent.join(default_leaf)
                }
            }
            _ => PathBuf::from(default_leaf),
        }
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

fn format_figment_error(err: &figment::Error) -> String {
    let mut parts = Vec::new();
    for e in err.clone() {
        let path = if e.path.is_empty() {
            "<root>".to_string()
        } else {
            e.path.join(".")
        };
        let meta_hint = e
            .metadata
            .as_ref()
            .and_then(|m| m.source.as_ref())
            .map(|s| format!(" [source: {s}]"))
            .unwrap_or_default();
        parts.push(format!("field '{path}'{meta_hint}: {}", e.kind));
    }
    if parts.is_empty() {
        err.to_string()
    } else {
        parts.join("; ")
    }
}
