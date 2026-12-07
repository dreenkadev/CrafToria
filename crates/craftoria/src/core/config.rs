use std::path::{Path, PathBuf};

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

use crate::core::error::{CraftoriaError, Result};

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub allow_private_network: bool,
    pub max_concurrent_processes: usize,
    pub max_process_memory_bytes: Option<u64>,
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
pub struct ProvidersConfig {
    pub default_timeout_secs: u64,
    pub max_retries: u32,
    pub retry_base_delay_ms: u64,
    pub retry_max_delay_ms: u64,
    pub max_fallback_hops: usize,
    pub allow_private_endpoints: bool,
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
            },
            database: DatabaseConfig {
                path: PathBuf::from("data/craftoria.db"),
                read_pool_max_connections: 8,
                busy_timeout_ms: 5000,
                write_queue_capacity: 256,
            },
            runtime: RuntimeConfig::default(),
            providers: ProvidersConfig {
                default_timeout_secs: 60,
                max_retries: 2,
                retry_base_delay_ms: 250,
                retry_max_delay_ms: 5000,
                max_fallback_hops: 3,
                allow_private_endpoints: false,
            },
            tools: ToolsConfig::default(),
            skills: SkillsConfig::default(),
            automation: AutomationConfig::default(),
            workspace: WorkspaceConfig::default(),
            channels: ChannelsConfig::default(),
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

        let mut cfg: Self = figment
            .extract()
            .map_err(|e| CraftoriaError::Config(format!("invalid configuration: {e}")))?;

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
        Ok(())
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

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}
