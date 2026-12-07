use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::core::config::PluginsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::plugins::model::{PluginApprovalStatus, PluginLifecycleState, PluginRecord};
use crate::plugins::service::PluginService;
use crate::sdk::{PluginRuntimeSpec, SandboxPolicy};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::prompt_guard::wrap_untrusted_content;
use crate::security::redaction::{SecretRedactor, SecretStore};
use crate::tools::process::{ProcessManager, SpawnOptions, resolve_shell_or_direct};
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::tools::ssrf::SsrfPolicy;

/// Trait for registered in-process Rust SDK plugin handlers (`L7`/`L1`).
#[async_trait]
pub trait InProcessPluginEntrypoint: Send + Sync {
    async fn call(&self, tool_name: &str, ctx: &ToolContext, args: Value) -> Result<Value>;
}

#[derive(Default, Clone)]
pub struct InProcessPluginRegistry {
    handlers: Arc<RwLock<std::collections::HashMap<String, Arc<dyn InProcessPluginEntrypoint>>>>,
}

impl InProcessPluginRegistry {
    pub async fn register(
        &self,
        key: impl Into<String>,
        handler: Arc<dyn InProcessPluginEntrypoint>,
    ) {
        self.handlers.write().await.insert(key.into(), handler);
    }

    pub async fn get(&self, key: &str) -> Option<Arc<dyn InProcessPluginEntrypoint>> {
        self.handlers.read().await.get(key).cloned()
    }
}

/// Live sandboxed `ToolHandler` registered in `ToolRegistry` for active `L1` plugin tools.
/// Enforces `I5` sandbox constraints, `I4` secret redaction, `I10` untrusted delimiters,
/// and crash isolation (`AC-L1-002`) so a plugin crash/panic disables the plugin without crashing Craftoria.
pub struct PluginToolHandler {
    pub registered_name: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub local_tool_name: String,
    pub tool_path: Option<String>,
    pub untrusted_output: bool,
    pub timeout_override: Option<u64>,
    pub service: PluginService,
    pub process_manager: ProcessManager,
    pub ssrf: SsrfPolicy,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub config: PluginsConfig,
    pub in_process: InProcessPluginRegistry,
}

#[async_trait]
impl ToolHandler for PluginToolHandler {
    fn name(&self) -> &str {
        &self.registered_name
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolHandlerOutput> {
        let plugin = self
            .service
            .get_plugin(&self.plugin_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "PLUGIN_NOT_FOUND",
                    format!("plugin '{}' no longer exists", self.plugin_name),
                )
            })?;

        if plugin.lifecycle_state != PluginLifecycleState::Active
            || !plugin.enabled
            || plugin.approval_status != PluginApprovalStatus::Approved
        {
            return Err(CraftoriaError::forbidden(
                "PLUGIN_NOT_ACTIVE",
                format!(
                    "plugin '{}' cannot execute while state={:?}, enabled={}, approval={:?}",
                    plugin.name, plugin.lifecycle_state, plugin.enabled, plugin.approval_status
                ),
            ));
        }

        let policy = effective_policy(&plugin.sandbox_policy, &self.config, self.timeout_override);
        let outcome = match &plugin.manifest.runtime {
            PluginRuntimeSpec::SubprocessRpc {
                command,
                args: static_args,
                cwd,
                ..
            } => {
                self.execute_subprocess(
                    &plugin,
                    &policy,
                    command,
                    static_args,
                    cwd.as_deref(),
                    ctx,
                    args,
                )
                .await
            }
            PluginRuntimeSpec::Http {
                base_url,
                auth_header,
                auth_prefix,
                secret_ref_name,
                headers,
                ..
            } => {
                self.execute_http(
                    &plugin,
                    &policy,
                    base_url,
                    auth_header.as_deref(),
                    auth_prefix.as_deref(),
                    secret_ref_name.as_deref(),
                    headers,
                    args,
                )
                .await
            }
            PluginRuntimeSpec::SdkInProcess { entrypoint } => {
                self.execute_in_process(&plugin, &policy, entrypoint, ctx, args)
                    .await
            }
        };

        match outcome {
            Ok(raw_text) => {
                let redacted = self.redactor.redact_str(&raw_text);
                let final_text = if self.untrusted_output {
                    wrap_untrusted_content("plugin", &self.registered_name, &redacted)
                } else {
                    redacted
                };
                Ok(ToolHandlerOutput::text(final_text))
            }
            Err(ExecFailure::Crashed(reason)) => {
                // `AC-L1-002`: crash isolates & disables plugin without crashing Rust backend.
                let _ = self
                    .service
                    .isolate_crashed_plugin(
                        &plugin.id,
                        &format!(
                            "plugin '{}' crashed during tool '{}' execution: {reason}",
                            plugin.name, self.local_tool_name
                        ),
                        &ctx.correlation_id,
                    )
                    .await;
                Err(CraftoriaError::bad_request(
                    "PLUGIN_CRASHED_ISOLATED",
                    format!(
                        "plugin '{}' crashed and was isolated/disabled cleanly: {reason}",
                        plugin.name
                    ),
                ))
            }
            Err(ExecFailure::Err(e)) => Err(e),
        }
    }
}

enum ExecFailure {
    Crashed(String),
    Err(CraftoriaError),
}

impl PluginToolHandler {
    #[allow(clippy::too_many_arguments)]
    async fn execute_subprocess(
        &self,
        plugin: &PluginRecord,
        policy: &SandboxPolicy,
        command: &str,
        static_args: &[String],
        manifest_cwd: Option<&str>,
        ctx: &ToolContext,
        args: Value,
    ) -> std::result::Result<String, ExecFailure> {
        if !self.config.allow_subprocess_plugins || !policy.allow_process {
            return Err(ExecFailure::Err(CraftoriaError::forbidden(
                "PLUGIN_SANDBOX_PROCESS_DENIED",
                format!(
                    "plugin '{}' lacks approved process:exec sandbox permission",
                    plugin.name
                ),
            )));
        }

        let work_dir = resolve_plugin_cwd(
            ctx.workspace_root.as_deref(),
            plugin.install_dir.as_deref(),
            manifest_cwd,
        )
        .map_err(ExecFailure::Err)?;

        let (program, cmd_args) = resolve_shell_or_direct(command, static_args);

        let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string());
        let mut extra_env = vec![
            ("CRAFTORIA_PLUGIN_NAME".to_string(), plugin.name.clone()),
            (
                "CRAFTORIA_PLUGIN_TOOL".to_string(),
                self.local_tool_name.clone(),
            ),
            ("CRAFTORIA_PLUGIN_ARGS_JSON".to_string(), args_json),
            (
                "CRAFTORIA_SANDBOX_FS_READ".to_string(),
                policy.allow_fs_read.to_string(),
            ),
            (
                "CRAFTORIA_SANDBOX_FS_WRITE".to_string(),
                policy.allow_fs_write.to_string(),
            ),
            (
                "CRAFTORIA_SANDBOX_NET".to_string(),
                policy.allow_network.to_string(),
            ),
        ];

        // Inject ONLY secrets explicitly listed in `approved_secret_refs` (`I4`/`I5`).
        for secret_name in &policy.approved_secret_refs {
            if let Ok(Some(secret_val)) = resolve_secret_by_name(&self.secrets, secret_name).await {
                let env_key = format!(
                    "CRAFTORIA_PLUGIN_SECRET_{}",
                    sanitize_env_ident(secret_name)
                );
                extra_env.push((env_key, secret_val));
            }
        }

        let timeout = Duration::from_secs(policy.timeout_secs.max(1));
        let res = self
            .process_manager
            .run_foreground(
                SpawnOptions {
                    task_id: ctx.task_id.clone(),
                    agent_id: ctx.agent_id.clone(),
                    workspace_id: ctx.workspace_id.clone(),
                    cwd: work_dir,
                    program,
                    args: cmd_args,
                    env_passthrough: Vec::new(),
                    extra_env,
                    max_memory_bytes: policy.max_memory_bytes,
                },
                timeout,
                CancellationToken::new(),
            )
            .await
            .map_err(|e| ExecFailure::Crashed(format!("failed spawning subprocess: {e}")))?;

        if res.timed_out {
            return Err(ExecFailure::Crashed(format!(
                "subprocess timed out after {}s",
                timeout.as_secs()
            )));
        }
        if let Some(sig) = res.signal {
            return Err(ExecFailure::Crashed(format!(
                "subprocess terminated by signal {sig}"
            )));
        }

        let combined_err = res.stderr.trim();
        let combined_out = res.stdout.trim();
        let exit_code = res.exit_code.unwrap_or(-1);
        if exit_code != 0 {
            // Treat crash / abort / panic / non-zero subprocess failure as a plugin crash for isolation.
            return Err(ExecFailure::Crashed(format!(
                "exited with code {exit_code}: {}",
                if combined_err.is_empty() {
                    combined_out
                } else {
                    combined_err
                }
            )));
        }

        if let Ok(parsed) = serde_json::from_str::<Value>(combined_out) {
            if parsed.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                let msg = parsed
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("plugin returned ok=false");
                if parsed.get("crash").and_then(|v| v.as_bool()) == Some(true) {
                    return Err(ExecFailure::Crashed(msg.to_string()));
                }
                return Err(ExecFailure::Err(CraftoriaError::bad_request(
                    "PLUGIN_EXECUTION_FAILED",
                    msg.to_string(),
                )));
            }
            if let Some(out) = parsed.get("output") {
                return Ok(match out {
                    Value::String(s) => s.clone(),
                    other => serde_json::to_string_pretty(other).unwrap_or_default(),
                });
            }
        }

        Ok(combined_out.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_http(
        &self,
        plugin: &PluginRecord,
        policy: &SandboxPolicy,
        base_url: &str,
        auth_header: Option<&str>,
        auth_prefix: Option<&str>,
        secret_ref_name: Option<&str>,
        extra_headers: &std::collections::HashMap<String, String>,
        args: Value,
    ) -> std::result::Result<String, ExecFailure> {
        if !self.config.allow_http_plugins || !policy.allow_network {
            return Err(ExecFailure::Err(CraftoriaError::forbidden(
                "PLUGIN_SANDBOX_NETWORK_DENIED",
                format!(
                    "plugin '{}' lacks approved network sandbox permission",
                    plugin.name
                ),
            )));
        }

        let suffix = self
            .tool_path
            .as_deref()
            .unwrap_or(self.local_tool_name.as_str())
            .trim_start_matches('/');
        let base = base_url.trim_end_matches('/');
        let target_url = if suffix.is_empty() {
            base.to_string()
        } else {
            format!("{base}/{suffix}")
        };

        let mut hdrs = HeaderMap::new();
        for (k, v) in extra_headers {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                hdrs.insert(hn, hv);
            }
        }

        if let Some(sec_name) = secret_ref_name {
            if !policy.approved_secret_refs.iter().any(|s| s == sec_name) {
                return Err(ExecFailure::Err(CraftoriaError::forbidden(
                    "PLUGIN_SECRET_NOT_APPROVED",
                    format!(
                        "plugin '{}' secret_ref '{}' is not in approved_secret_refs",
                        plugin.name, sec_name
                    ),
                )));
            }
            if let Ok(Some(sec_val)) = resolve_secret_by_name(&self.secrets, sec_name).await {
                let hname = auth_header.unwrap_or("authorization");
                let hval_str = match auth_prefix {
                    Some(prefix) if prefix.is_empty() => sec_val,
                    Some(prefix) => format!("{prefix}{sec_val}"),
                    None if hname.eq_ignore_ascii_case("authorization") => {
                        format!("Bearer {sec_val}")
                    }
                    None => sec_val,
                };
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(hname.as_bytes()),
                    HeaderValue::from_str(&hval_str),
                ) {
                    hdrs.insert(hn, hv);
                }
            }
        }

        let payload_json = serde_json::json!({
            "plugin": plugin.name,
            "tool": self.local_tool_name,
            "args": args,
        });

        let timeout = Duration::from_secs(policy.timeout_secs.max(1));
        let pinned = self
            .ssrf
            .validate_and_resolve_url(&target_url)
            .await
            .map_err(ExecFailure::Err)?;
        let client = self
            .ssrf
            .build_pinned_client(&pinned, timeout)
            .map_err(ExecFailure::Err)?;
        let resp = client
            .post(pinned.url)
            .headers(hdrs)
            .json(&payload_json)
            .send()
            .await
            .map_err(|e| ExecFailure::Crashed(format!("plugin HTTP transport failure: {e}")))?;

        let status = resp.status().as_u16();
        // Stream HTTP plugin response capped to `policy.max_output_bytes` so a malicious
        // plugin cannot OOM the backend (`F-30`).
        let mut resp = resp;
        let max_bytes = policy.max_output_bytes.max(1024);
        let mut bytes = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| ExecFailure::Crashed(format!("plugin HTTP body read failed: {e}")))?
        {
            let remaining = max_bytes.saturating_sub(bytes.len());
            if remaining == 0 {
                break;
            }
            let take = chunk.len().min(remaining);
            bytes.extend_from_slice(&chunk[..take]);
            if bytes.len() >= max_bytes {
                break;
            }
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if status >= 500 {
            return Err(ExecFailure::Crashed(format!(
                "plugin HTTP endpoint failed with HTTP {status}: {text}"
            )));
        }
        if status >= 400 {
            return Err(ExecFailure::Err(CraftoriaError::bad_request(
                "PLUGIN_HTTP_ERROR",
                format!("plugin HTTP endpoint returned HTTP {status}: {text}"),
            )));
        }

        Ok(text)
    }

    async fn execute_in_process(
        &self,
        plugin: &PluginRecord,
        policy: &SandboxPolicy,
        entrypoint: &str,
        ctx: &ToolContext,
        args: Value,
    ) -> std::result::Result<String, ExecFailure> {
        let key = format!("{}:{}", plugin.name, entrypoint);
        let handler = match self.in_process.get(&key).await {
            Some(h) => h,
            None => self.in_process.get(entrypoint).await.ok_or_else(|| {
                ExecFailure::Crashed(format!(
                    "no in-process handler registered for entrypoint '{entrypoint}'"
                ))
            })?,
        };

        let tool_name = self.local_tool_name.clone();
        let ctx_owned = ctx.clone();
        let timeout = Duration::from_secs(policy.timeout_secs.max(1));

        let join = tokio::time::timeout(
            timeout,
            tokio::spawn(async move { handler.call(&tool_name, &ctx_owned, args).await }),
        )
        .await;

        match join {
            Err(_) => Err(ExecFailure::Crashed(format!(
                "in-process plugin timed out after {}s",
                timeout.as_secs()
            ))),
            Ok(Err(join_err)) => {
                if join_err.is_panic() {
                    Err(ExecFailure::Crashed(format!(
                        "in-process plugin panicked: {join_err}"
                    )))
                } else {
                    Err(ExecFailure::Crashed(format!(
                        "in-process plugin aborted: {join_err}"
                    )))
                }
            }
            Ok(Ok(Err(err))) => Err(ExecFailure::Err(err)),
            Ok(Ok(Ok(val))) => Ok(match val {
                Value::String(s) => s,
                other => serde_json::to_string_pretty(&other).unwrap_or_default(),
            }),
        }
    }
}

fn effective_policy(
    stored: &SandboxPolicy,
    cfg: &PluginsConfig,
    tool_timeout: Option<u64>,
) -> SandboxPolicy {
    let mut p = stored.clone();
    let max_t = cfg.default_timeout_secs.max(1);
    p.timeout_secs = tool_timeout.unwrap_or(p.timeout_secs).min(max_t).max(1);
    p.max_output_bytes = p.max_output_bytes.min(cfg.max_output_bytes).max(1024);
    if let Some(mem_cap) = cfg.max_memory_bytes {
        p.max_memory_bytes = Some(
            p.max_memory_bytes
                .map(|m| m.min(mem_cap))
                .unwrap_or(mem_cap),
        );
    }
    p
}

fn resolve_plugin_cwd(
    workspace_root: Option<&std::path::Path>,
    install_dir: Option<&str>,
    manifest_cwd: Option<&str>,
) -> Result<std::path::PathBuf> {
    if let Some(ws) = workspace_root {
        let ws_canon = canonicalize_in_workspace(ws, ".", false)?;
        if let Some(sub) = manifest_cwd {
            return canonicalize_in_workspace(&ws_canon, sub, false);
        }
        return Ok(ws_canon);
    }
    if let Some(inst) = install_dir {
        let p = std::path::Path::new(inst);
        if p.exists() {
            return Ok(p.to_path_buf());
        }
    }
    std::env::current_dir()
        .map_err(|e| CraftoriaError::Internal(format!("resolve plugin cwd: {e}")))
}

async fn resolve_secret_by_name(
    secrets: &Arc<dyn SecretStore>,
    name: &str,
) -> Result<Option<String>> {
    let refs = secrets.list_references().await?;
    let Some(found) = refs.into_iter().find(|r| r.name == name) else {
        return Ok(None);
    };
    let val = secrets.resolve_secret(&found.id).await?;
    Ok(Some(val))
}

fn sanitize_env_ident(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}
