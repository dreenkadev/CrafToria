use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio_util::sync::CancellationToken;
use tracing::warn;
use url::Url;

use crate::core::error::{CraftoriaError, Result};
use crate::core::types::RiskTier;
use crate::security::path_guard::canonicalize_in_workspace;
use crate::security::prompt_guard::contains_suspicious_override;
use crate::security::redaction::{SecretRedactor, SecretStore};
use crate::storage::sqlite::Database;
use crate::tools::process::{ProcessManager, SpawnOptions, resolve_shell_or_direct};
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};
use crate::tools::ssrf::SsrfPolicy;
use crate::tools::terminal::classify_command_risk;

/// Validated execution handler specification stored inside `tools.config_json` for `D8` custom tools.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CustomHandlerSpec {
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        cwd: Option<String>,
        timeout_secs: Option<u64>,
        #[serde(default)]
        env_passthrough: Vec<String>,
    },
    Http {
        #[serde(default = "default_http_method")]
        method: String,
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
        secret_ref_id: Option<String>,
        auth_header: Option<String>,
        timeout_secs: Option<u64>,
    },
}

fn default_http_method() -> String {
    "POST".to_string()
}

/// Extract and validate an optional `CustomHandlerSpec` from `tools.config_json`.
///
/// Supports either `{ "handler": { "type": "command" | "http", ... } }` or top-level `{ "type": ... }`.
pub fn parse_and_validate_custom_handler(
    config_json: &serde_json::Value,
) -> Result<Option<CustomHandlerSpec>> {
    let raw_handler = if let Some(h) = config_json.get("handler") {
        if h.is_null() {
            return Ok(None);
        }
        h
    } else if config_json.get("type").is_some() {
        config_json
    } else {
        return Ok(None);
    };

    let spec: CustomHandlerSpec = serde_json::from_value(raw_handler.clone()).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_CUSTOM_TOOL_HANDLER",
            format!("invalid custom tool handler specification: {e}"),
        )
    })?;

    validate_handler_spec(&spec)?;
    Ok(Some(spec))
}

pub fn validate_handler_spec(spec: &CustomHandlerSpec) -> Result<()> {
    match spec {
        CustomHandlerSpec::Command {
            command,
            args,
            timeout_secs,
            ..
        } => {
            if command.trim().is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_CUSTOM_TOOL_HANDLER",
                    "custom command tool handler requires a non-empty command",
                ));
            }
            let full = if args.is_empty() {
                command.clone()
            } else {
                format!("{} {}", command, args.join(" "))
            };
            if classify_command_risk(&full) == Some(RiskTier::Prohibited) {
                return Err(CraftoriaError::forbidden(
                    "COMMAND_PROHIBITED",
                    "custom command handler matches prohibited command policy",
                ));
            }
            if let Some(t) = timeout_secs
                && (*t == 0 || *t > 300)
            {
                return Err(CraftoriaError::validation(
                    "INVALID_CUSTOM_TOOL_HANDLER",
                    "custom command timeout_secs must be between 1 and 300",
                ));
            }
            Ok(())
        }
        CustomHandlerSpec::Http {
            method,
            url,
            headers,
            timeout_secs,
            ..
        } => {
            let method_upper = method.trim().to_ascii_uppercase();
            if !matches!(
                method_upper.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
            ) {
                return Err(CraftoriaError::validation(
                    "INVALID_CUSTOM_TOOL_HANDLER",
                    format!("unsupported custom HTTP method '{method}'"),
                ));
            }
            let parsed = Url::parse(url.trim()).map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_CUSTOM_TOOL_HANDLER",
                    format!("invalid custom HTTP URL '{url}': {e}"),
                )
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(CraftoriaError::forbidden(
                    "SSRF_SCHEME_BLOCKED",
                    "custom HTTP handler URL scheme must be http or https",
                ));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(CraftoriaError::forbidden(
                    "SSRF_CREDENTIALS_BLOCKED",
                    "custom HTTP URL cannot embed credentials",
                ));
            }
            for (k, v) in headers {
                HeaderName::from_bytes(k.as_bytes()).map_err(|e| {
                    CraftoriaError::validation(
                        "INVALID_CUSTOM_TOOL_HANDLER",
                        format!("invalid header name '{k}': {e}"),
                    )
                })?;
                HeaderValue::from_str(v).map_err(|e| {
                    CraftoriaError::validation(
                        "INVALID_CUSTOM_TOOL_HANDLER",
                        format!("invalid header value for '{k}': {e}"),
                    )
                })?;
            }
            if let Some(t) = timeout_secs
                && (*t == 0 || *t > 120)
            {
                return Err(CraftoriaError::validation(
                    "INVALID_CUSTOM_TOOL_HANDLER",
                    "custom HTTP timeout_secs must be between 1 and 120",
                ));
            }
            Ok(())
        }
    }
}

/// Live runtime `ToolHandler` for `D8` custom tools (`command` via `D4`/`I5`/`I6`, `http` via `SsrfPolicy`/`I4`).
#[derive(Clone)]
pub struct CustomToolHandler {
    pub name: String,
    pub spec: CustomHandlerSpec,
    pub processes: ProcessManager,
    pub ssrf: SsrfPolicy,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub default_timeout_secs: u64,
}

#[async_trait]
impl ToolHandler for CustomToolHandler {
    fn name(&self) -> &str {
        &self.name
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        self.execute_cancellable(ctx, args, CancellationToken::new())
            .await
    }

    async fn execute_cancellable(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
        cancel: CancellationToken,
    ) -> Result<ToolHandlerOutput> {
        match &self.spec {
            CustomHandlerSpec::Command {
                command,
                args: fixed_args,
                cwd,
                timeout_secs,
                env_passthrough,
            } => {
                let root = ctx.workspace_root.as_deref().ok_or_else(|| {
                    CraftoriaError::forbidden(
                        "NO_WORKSPACE_ASSIGNED",
                        "custom command tool requires an assigned workspace",
                    )
                })?;
                let safe_cwd = match cwd.as_deref() {
                    Some(rel) if !rel.trim().is_empty() => {
                        canonicalize_in_workspace(root, rel, false)?
                    }
                    _ => canonicalize_in_workspace(root, "", false)?,
                };
                if !safe_cwd.is_dir() {
                    return Err(CraftoriaError::validation(
                        "INVALID_CWD",
                        "custom tool cwd is not an existing directory in workspace",
                    ));
                }

                let full_cmd = if fixed_args.is_empty() {
                    command.clone()
                } else {
                    format!("{} {}", command, fixed_args.join(" "))
                };
                if classify_command_risk(&full_cmd) == Some(RiskTier::Prohibited) {
                    return Err(CraftoriaError::forbidden(
                        "COMMAND_PROHIBITED",
                        "custom command handler matches prohibited command policy",
                    ));
                }

                // Pass tool JSON args out-of-band via `CRAFTORIA_TOOL_ARGS` without shell interpolation (`I5`).
                let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string());
                let (program, prog_args) = resolve_shell_or_direct(command, fixed_args);
                let timeout = Duration::from_secs(
                    timeout_secs
                        .unwrap_or(self.default_timeout_secs)
                        .clamp(1, 300),
                );
                let res = self
                    .processes
                    .run_foreground(
                        SpawnOptions {
                            task_id: ctx.task_id.clone(),
                            agent_id: ctx.agent_id.clone(),
                            workspace_id: ctx.workspace_id.clone(),
                            cwd: safe_cwd,
                            program,
                            args: prog_args,
                            env_passthrough: env_passthrough.clone(),
                            extra_env: vec![("CRAFTORIA_TOOL_ARGS".to_string(), args_json)],
                            max_memory_bytes: None,
                        },
                        timeout,
                        cancel,
                    )
                    .await?;

                if res.timed_out {
                    return Err(CraftoriaError::ProviderTimeout(format!(
                        "custom tool '{}' timed out after {:?}",
                        self.name, timeout
                    )));
                }
                if res.cancelled {
                    return Err(CraftoriaError::Internal(format!(
                        "custom tool '{}' was cancelled",
                        self.name
                    )));
                }

                Ok(ToolHandlerOutput::text(
                    serde_json::json!({
                        "status": if res.exit_code == Some(0) { "succeeded" } else { "non_zero_exit" },
                        "process_id": res.process_id,
                        "exit_code": res.exit_code,
                        "duration_ms": res.duration_ms,
                        "stdout": res.stdout,
                        "stderr": res.stderr,
                    })
                    .to_string(),
                ))
            }
            CustomHandlerSpec::Http {
                method,
                url,
                headers,
                secret_ref_id,
                auth_header,
                timeout_secs,
            } => {
                let timeout = Duration::from_secs(
                    timeout_secs
                        .unwrap_or(self.default_timeout_secs)
                        .clamp(1, 120),
                );
                let parsed_method = Method::from_bytes(
                    method.trim().to_ascii_uppercase().as_bytes(),
                )
                .map_err(|_| {
                    CraftoriaError::validation(
                        "INVALID_CUSTOM_TOOL_HANDLER",
                        format!("invalid HTTP method '{method}'"),
                    )
                })?;

                let mut hdrs = HeaderMap::new();
                for (k, v) in headers {
                    if let (Ok(name), Ok(val)) = (
                        HeaderName::from_bytes(k.as_bytes()),
                        HeaderValue::from_str(v),
                    ) {
                        hdrs.insert(name, val);
                    }
                }
                if let Some(ref_id) = secret_ref_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    let secret = self.secrets.resolve_secret(ref_id).await?;
                    let hdr_name_str = auth_header.as_deref().unwrap_or("Authorization");
                    let hdr_name =
                        HeaderName::from_bytes(hdr_name_str.as_bytes()).map_err(|e| {
                            CraftoriaError::validation(
                                "INVALID_CUSTOM_TOOL_HANDLER",
                                format!("invalid auth_header '{hdr_name_str}': {e}"),
                            )
                        })?;
                    let hdr_val_str = if hdr_name_str.eq_ignore_ascii_case("authorization")
                        && !secret.starts_with("Bearer ")
                    {
                        format!("Bearer {secret}")
                    } else {
                        secret
                    };
                    let hdr_val = HeaderValue::from_str(&hdr_val_str).map_err(|e| {
                        CraftoriaError::Internal(format!("invalid secret header value: {e}"))
                    })?;
                    hdrs.insert(hdr_name, hdr_val);
                }

                let resp = send_guarded_custom_http(
                    &self.ssrf,
                    parsed_method,
                    url,
                    hdrs,
                    Some(&args),
                    timeout,
                    1024 * 1024,
                )
                .await?;

                let text = self
                    .redactor
                    .redact_str(&String::from_utf8_lossy(&resp.body));
                let suspicious = contains_suspicious_override(&text);

                Ok(ToolHandlerOutput::text(
                    serde_json::json!({
                        "status": resp.status,
                        "final_url": resp.final_url,
                        "content_type": resp.content_type,
                        "untrusted_source": true,
                        "suspicious_prompt_injection_detected": suspicious,
                        "body": text,
                    })
                    .to_string(),
                ))
            }
        }
    }
}

async fn send_guarded_custom_http(
    ssrf: &SsrfPolicy,
    method: Method,
    raw_url: &str,
    headers: HeaderMap,
    json_body: Option<&serde_json::Value>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<crate::tools::ssrf::GuardedHttpResponse> {
    let mut current_url = raw_url.to_string();
    let mut cur_method = method;
    let initial_origin = url::Url::parse(raw_url)
        .ok()
        .and_then(|u| crate::tools::ssrf::url_origin_key(&u));

    for hop in 0..=ssrf.max_redirects {
        let pinned = ssrf.validate_and_resolve_url(&current_url).await?;
        let client = ssrf.build_pinned_client(&pinned, timeout)?;
        let same_origin = initial_origin.is_some()
            && initial_origin == crate::tools::ssrf::url_origin_key(&pinned.url);
        let hop_headers = if same_origin {
            headers.clone()
        } else {
            crate::tools::ssrf::strip_sensitive_headers(&headers)
        };
        let mut req = client
            .request(cur_method.clone(), pinned.url.clone())
            .headers(hop_headers);
        if matches!(
            cur_method,
            Method::POST | Method::PUT | Method::PATCH | Method::DELETE
        ) && let Some(body) = json_body
        {
            req = req.json(body);
        }

        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                CraftoriaError::ProviderTimeout(format!(
                    "custom HTTP request to '{}' timed out",
                    pinned.host
                ))
            } else {
                CraftoriaError::ProviderUnavailable {
                    code: "NETWORK_ERROR",
                    message: format!("custom HTTP request failed: {e}"),
                    retryable: true,
                }
            }
        })?;

        let status = resp.status();
        if status.is_redirection() {
            if hop >= ssrf.max_redirects {
                return Err(CraftoriaError::bad_request(
                    "TOO_MANY_REDIRECTS",
                    "custom HTTP tool exceeded redirect limit",
                ));
            }
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(CraftoriaError::bad_request(
                    "INVALID_REDIRECT",
                    "redirect missing Location header",
                ));
            };
            let next = pinned.url.join(loc).map_err(|e| {
                CraftoriaError::bad_request(
                    "INVALID_REDIRECT",
                    format!("invalid redirect URL: {e}"),
                )
            })?;
            if status == reqwest::StatusCode::SEE_OTHER
                || ((status == reqwest::StatusCode::MOVED_PERMANENTLY
                    || status == reqwest::StatusCode::FOUND)
                    && cur_method == Method::POST)
            {
                cur_method = Method::GET;
            }
            current_url = next.to_string();
            continue;
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        let mut resp = resp;
        if let Some(len) = resp.content_length()
            && len as usize > max_bytes
        {
            return Err(CraftoriaError::bad_request(
                "RESPONSE_TOO_LARGE",
                format!("custom HTTP response exceeded {max_bytes} byte cap"),
            ));
        }
        let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
        while let Some(chunk) =
            resp.chunk()
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "NETWORK_ERROR",
                    message: format!("failed reading custom HTTP response: {e}"),
                    retryable: true,
                })?
        {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(CraftoriaError::bad_request(
                    "RESPONSE_TOO_LARGE",
                    format!("custom HTTP response exceeded {max_bytes} byte cap"),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(crate::tools::ssrf::GuardedHttpResponse {
            final_url: pinned.url.to_string(),
            status: status.as_u16(),
            content_type,
            body: bytes,
        });
    }

    Err(CraftoriaError::bad_request(
        "TOO_MANY_REDIRECTS",
        "exceeded redirect limit",
    ))
}

/// Register persisted enabled `D8` custom tools from SQLite into `ToolRegistry` (used on startup & reload).
pub async fn reload_persisted_custom_tools(
    db: &Database,
    registry: &ToolRegistry,
    processes: &ProcessManager,
    ssrf: &SsrfPolicy,
    secrets: &Arc<dyn SecretStore>,
    redactor: &SecretRedactor,
    default_timeout_secs: u64,
) -> Result<usize> {
    let rows = sqlx::query(
        "SELECT name, config_json FROM tools WHERE source_type = 'custom' AND enabled = 1 ORDER BY name ASC",
    )
    .fetch_all(db.read_pool())
    .await?;

    let mut loaded = 0usize;
    for row in rows {
        let name: String = row.get("name");
        let cfg_raw: String = row.get("config_json");
        let cfg_val: serde_json::Value = serde_json::from_str(&cfg_raw).unwrap_or_default();
        match parse_and_validate_custom_handler(&cfg_val) {
            Ok(Some(spec)) => {
                if let Err(err) = registry.register_external_handler(
                    "custom",
                    Arc::new(CustomToolHandler {
                        name: name.clone(),
                        spec,
                        processes: processes.clone(),
                        ssrf: ssrf.clone(),
                        secrets: secrets.clone(),
                        redactor: redactor.clone(),
                        default_timeout_secs,
                    }),
                ) {
                    warn!(tool = %name, error = %err, "skipping persisted custom tool shadowing built-in tool");
                } else {
                    loaded += 1;
                }
            }
            Ok(None) => {}
            Err(err) => {
                warn!(tool = %name, error = %err, "skipping invalid persisted custom tool handler on startup");
            }
        }
    }
    Ok(loaded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_handler_validator_rejects_prohibited_cmd_and_bad_scheme() {
        let bad_cmd = serde_json::json!({
            "handler": {
                "type": "command",
                "command": "rm -rf /",
            }
        });
        assert!(parse_and_validate_custom_handler(&bad_cmd).is_err());

        let bad_scheme = serde_json::json!({
            "handler": {
                "type": "http",
                "method": "POST",
                "url": "file:///etc/passwd",
            }
        });
        assert!(parse_and_validate_custom_handler(&bad_scheme).is_err());

        let valid_cmd = serde_json::json!({
            "handler": {
                "type": "command",
                "command": "echo",
                "args": ["ok"]
            }
        });
        assert!(matches!(
            parse_and_validate_custom_handler(&valid_cmd).unwrap(),
            Some(CustomHandlerSpec::Command { .. })
        ));
    }
}
