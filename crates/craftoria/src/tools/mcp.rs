use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use sqlx::Row;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};
use url::Url;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain};
use crate::events::envelope::EventEnvelope;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::prompt_guard::contains_suspicious_override;
use crate::security::redaction::{SecretRedactor, SecretStore};
use crate::storage::insert_outbox_event;
use crate::storage::sqlite::Database;
use crate::tools::process::{ProcessManager, SpawnOptions};
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};
use crate::tools::ssrf::SsrfPolicy;

// ============================================================================
// Data Models (`D7`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    pub name: String,
    pub transport_type: String,
    pub endpoint_or_cmd: String,
    pub config_json: serde_json::Value,
    pub secret_ref_id: Option<String>,
    pub trust_approved: bool,
    pub health_status: String,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateMcpServerInput {
    pub name: String,
    pub transport_type: String,
    pub endpoint_or_cmd: String,
    #[serde(default)]
    pub config_json: Option<serde_json::Value>,
    pub secret_ref_id: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateMcpServerInput {
    pub trust_approved: Option<bool>,
    pub enabled: Option<bool>,
    pub endpoint_or_cmd: Option<String>,
    pub config_json: Option<serde_json::Value>,
    pub secret_ref_id: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct McpServerConfig {
    #[serde(default)]
    args: Vec<String>,
    env_secret_name: Option<String>,
    auth_header: Option<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
    default_risk_tier: Option<RiskTier>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpSyncSummary {
    pub server: McpServerRecord,
    pub registered_tools: Vec<String>,
    pub quarantined_tools: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct McpToolListItem {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(rename = "inputSchema", default)]
    input_schema: serde_json::Value,
}

// ============================================================================
// McpManager (`D7`)
// ============================================================================

/// Manages MCP server registrations (`trust_approved=0, enabled=0` default), JSON-RPC 2.0
/// `stdio`/`http`/`sse` transports, `M7` schema quarantine, secret injection (`I4`), and
/// mid-task disconnect handling (`AC-D7-001`, `AC-D7-002`).
#[derive(Clone)]
pub struct McpManager {
    db: Database,
    registry: ToolRegistry,
    processes: ProcessManager,
    ssrf: SsrfPolicy,
    secrets: Arc<dyn SecretStore>,
    redactor: SecretRedactor,
    audit: AuditLogger,
    events: crate::events::EventBus,
    request_timeout: Duration,
    clients: Arc<Mutex<HashMap<String, Arc<McpClientHandle>>>>,
}

struct McpClientHandle {
    server_id: String,
    server_name: String,
    transport: McpTransport,
    disconnected: Arc<AtomicBool>,
}

enum McpTransport {
    Stdio(Arc<StdioTransportState>),
    Http(Arc<HttpTransportState>),
    Sse(Arc<SseTransportState>),
}

struct StdioTransportState {
    next_id: AtomicU64,
    stdin_tx: mpsc::Sender<String>,
    pending: PendingRpcMap,
    child: Mutex<Option<Child>>,
    scratch_dir: Mutex<Option<std::path::PathBuf>>,
    reader_task: Mutex<Option<JoinHandle<()>>>,
    writer_task: Mutex<Option<JoinHandle<()>>>,
}

struct HttpTransportState {
    endpoint_url: String,
    next_id: AtomicU64,
    headers: HeaderMap,
    session_id: Mutex<Option<String>>,
    ssrf: SsrfPolicy,
    timeout: Duration,
}

struct SseTransportState {
    post_url: String,
    next_id: AtomicU64,
    headers: HeaderMap,
    ssrf: SsrfPolicy,
    timeout: Duration,
    pending: PendingRpcMap,
    sse_task: Mutex<Option<JoinHandle<()>>>,
}

impl McpManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        registry: ToolRegistry,
        processes: ProcessManager,
        ssrf: SsrfPolicy,
        secrets: Arc<dyn SecretStore>,
        redactor: SecretRedactor,
        audit: AuditLogger,
        events: crate::events::EventBus,
        request_timeout: Duration,
    ) -> Self {
        Self {
            db,
            registry,
            processes,
            ssrf,
            secrets,
            redactor,
            audit,
            events,
            request_timeout: request_timeout.max(Duration::from_secs(2)),
            clients: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn list_servers(&self) -> Result<Vec<McpServerRecord>> {
        let rows = sqlx::query(
            "SELECT id, name, transport_type, endpoint_or_cmd, config_json, secret_ref_id, \
                    trust_approved, health_status, enabled, created_at, updated_at \
             FROM mcp_servers ORDER BY created_at DESC",
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_mcp_server).collect())
    }

    pub async fn get_server(&self, id: &str) -> Result<McpServerRecord> {
        let row = sqlx::query(
            "SELECT id, name, transport_type, endpoint_or_cmd, config_json, secret_ref_id, \
                    trust_approved, health_status, enabled, created_at, updated_at \
             FROM mcp_servers WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?;

        row.map(row_to_mcp_server).ok_or_else(|| {
            CraftoriaError::not_found(
                "MCP_SERVER_NOT_FOUND",
                format!("MCP server '{id}' not found"),
            )
        })
    }

    /// Register a new MCP server (`AC-D7-001`): always defaults to `trust_approved = false, enabled = false`.
    pub async fn create_server(
        &self,
        actor: &str,
        correlation_id: &str,
        input: CreateMcpServerInput,
    ) -> Result<McpServerRecord> {
        let name = input.name.trim().to_string();
        validate_mcp_server_name(&name)?;
        validate_transport_and_endpoint(&input.transport_type, &input.endpoint_or_cmd)?;

        let config_val = input.config_json.unwrap_or_else(|| serde_json::json!({}));
        let _parsed_cfg: McpServerConfig =
            serde_json::from_value(config_val.clone()).map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_MCP_CONFIG",
                    format!("invalid config_json: {e}"),
                )
            })?;

        let mut secret_ref_id = input.secret_ref_id;
        if let Some(raw_key) = input.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            let rec = self
                .secrets
                .put_secret(&format!("mcp_{name}"), raw_key)
                .await?;
            secret_ref_id = Some(rec.id);
        }

        let id = format!("mcp_{}", new_id());
        let now = now_utc_iso();
        let config_str = serde_json::to_string(&config_val)
            .map_err(|e| CraftoriaError::Internal(format!("serialize config_json: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        let insert_res = sqlx::query(
            "INSERT INTO mcp_servers \
             (id, name, transport_type, endpoint_or_cmd, config_json, secret_ref_id, trust_approved, health_status, enabled, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'unknown', 0, ?7, ?7)",
        )
        .bind(&id)
        .bind(&name)
        .bind(&input.transport_type)
        .bind(input.endpoint_or_cmd.trim())
        .bind(&config_str)
        .bind(&secret_ref_id)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(err) = insert_res {
            let msg = err.to_string();
            if msg.contains("UNIQUE") {
                return Err(CraftoriaError::Conflict {
                    code: "MCP_SERVER_NAME_CONFLICT",
                    message: format!("MCP server '{name}' already exists"),
                });
            }
            return Err(CraftoriaError::Database(err));
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "mcp_server.created".to_string(),
                    target_resource: format!("mcp_server:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "name": name,
                        "transport_type": input.transport_type,
                        "trust_approved": false,
                        "enabled": false,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.get_server(&id).await
    }

    /// Update trust approval, enabled state, or config for an MCP server (`AC-D7-001`, `AC-D7-002`).
    pub async fn update_server(
        &self,
        id: &str,
        actor: &str,
        correlation_id: &str,
        input: UpdateMcpServerInput,
    ) -> Result<McpServerRecord> {
        let existing = self.get_server(id).await?;
        let new_trust = input.trust_approved.unwrap_or(existing.trust_approved);
        let new_enabled = input.enabled.unwrap_or(existing.enabled);

        // Security Test #12 & `AC-D7-001`: untrusted MCP servers cannot be enabled.
        if new_enabled && !new_trust {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "mcp_server.enable_denied".to_string(),
                    target_resource: format!("mcp_server:{id}"),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "name": existing.name,
                        "reason": "cannot enable MCP server while trust_approved is false",
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::forbidden(
                "MCP_TRUST_REQUIRED",
                format!(
                    "MCP server '{}' cannot be enabled before trust_approved=true",
                    existing.name
                ),
            ));
        }

        let new_endpoint = input
            .endpoint_or_cmd
            .as_deref()
            .map(str::trim)
            .unwrap_or(&existing.endpoint_or_cmd)
            .to_string();
        validate_transport_and_endpoint(&existing.transport_type, &new_endpoint)?;

        let new_cfg = input.config_json.unwrap_or(existing.config_json.clone());
        let _parsed_cfg: McpServerConfig =
            serde_json::from_value(new_cfg.clone()).map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_MCP_CONFIG",
                    format!("invalid config_json: {e}"),
                )
            })?;
        let new_cfg_str = serde_json::to_string(&new_cfg)
            .map_err(|e| CraftoriaError::Internal(format!("serialize config_json: {e}")))?;

        let mut new_secret_ref = input.secret_ref_id.or(existing.secret_ref_id.clone());
        if let Some(raw_key) = input.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            let rec = self
                .secrets
                .put_secret(&format!("mcp_{}", existing.name), raw_key)
                .await?;
            new_secret_ref = Some(rec.id);
        }

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE mcp_servers \
             SET trust_approved = ?1, enabled = ?2, endpoint_or_cmd = ?3, config_json = ?4, \
                 secret_ref_id = ?5, updated_at = ?6 \
             WHERE id = ?7",
        )
        .bind(if new_trust { 1 } else { 0 })
        .bind(if new_enabled { 1 } else { 0 })
        .bind(&new_endpoint)
        .bind(&new_cfg_str)
        .bind(&new_secret_ref)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "mcp_server.updated".to_string(),
                    target_resource: format!("mcp_server:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "name": existing.name,
                        "trust_approved": new_trust,
                        "enabled": new_enabled,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        if !new_enabled || !new_trust {
            self.disconnect_server_internal(id, "unknown", actor, correlation_id)
                .await?;
            return self.get_server(id).await;
        }

        match self
            .connect_and_sync_server(id, actor, correlation_id)
            .await
        {
            Ok(summary) => Ok(summary.server),
            Err(err) => {
                warn!(server_id = %id, error = %err, "MCP server connect/sync failed during update");
                self.mark_server_disconnected(id, &existing.name, &err.client_message())
                    .await?;
                self.get_server(id).await
            }
        }
    }

    /// Connect to an approved+enabled MCP server, run `initialize` + `tools/list`,
    /// quarantine invalid tool schemas (`M7`), and register valid `mcp:<server>:<tool>` tools.
    pub async fn connect_and_sync_server(
        &self,
        server_id: &str,
        actor: &str,
        correlation_id: &str,
    ) -> Result<McpSyncSummary> {
        let server = self.get_server(server_id).await?;
        if !server.trust_approved || !server.enabled {
            return Err(CraftoriaError::forbidden(
                "MCP_TRUST_REQUIRED",
                "cannot connect to an unapproved or disabled MCP server",
            ));
        }

        // Replace any previously cached connection.
        self.close_client_only(server_id).await;

        let handle = self.establish_client(&server).await?;
        self.clients
            .lock()
            .await
            .insert(server_id.to_string(), handle.clone());

        let tools_res = handle.rpc_call("tools/list", serde_json::json!({})).await?;
        let raw_tools: Vec<McpToolListItem> = tools_res
            .get("tools")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| {
                CraftoriaError::Internal(format!("malformed MCP tools/list response: {e}"))
            })?
            .unwrap_or_default();

        let cfg: McpServerConfig =
            serde_json::from_value(server.config_json.clone()).unwrap_or_default();
        let default_risk = cfg.default_risk_tier.unwrap_or(RiskTier::High);

        let mut registered_tools = Vec::new();
        let mut quarantined_tools = Vec::new();
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        // Disable stale tools from this server before enabling current list.
        sqlx::query("UPDATE tools SET enabled = 0 WHERE mcp_server_id = ?1")
            .bind(&server.id)
            .execute(&mut *tx)
            .await?;

        for item in raw_tools {
            let namespaced = format!("mcp:{}:{}", server.name, item.name.trim());
            if let Err(reason) = validate_mcp_tool_candidate(&namespaced, &item) {
                quarantined_tools.push(namespaced.clone());
                self.audit
                    .record_in_tx(
                        &mut tx,
                        AuditEntry {
                            actor_type: "system".to_string(),
                            actor_id: Some(actor.to_string()),
                            action: "mcp.tool_quarantined".to_string(),
                            target_resource: format!("tool:{namespaced}"),
                            outcome: "deny".to_string(),
                            metadata: serde_json::json!({
                                "mcp_server_id": server.id,
                                "mcp_server_name": server.name,
                                "raw_tool_name": item.name,
                                "reason": reason,
                            }),
                            correlation_id: Some(correlation_id.to_string()),
                        },
                    )
                    .await?;
                continue;
            }

            let schema_str = serde_json::to_string(&item.input_schema)
                .map_err(|e| CraftoriaError::Internal(format!("serialize inputSchema: {e}")))?;
            let desc = item
                .description
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| {
                    format!("MCP tool '{}' from server '{}'", item.name, server.name)
                });
            let tool_config_str = serde_json::json!({
                "read_only": false,
                "untrusted_output": true,
                "category": "mcp",
                "tags": ["mcp", server.name],
                "mcp_remote_name": item.name,
            })
            .to_string();
            let tool_id = format!("tl_{}", new_id());

            // Upsert by unique name only if not owned by a built-in/unrelated source.
            let existing_row =
                sqlx::query("SELECT id, source_type, mcp_server_id FROM tools WHERE name = ?1")
                    .bind(&namespaced)
                    .fetch_optional(&mut *tx)
                    .await?;

            if let Some(ex) = existing_row {
                let ex_id: String = ex.get("id");
                let ex_source: String = ex.get("source_type");
                let ex_srv: Option<String> = ex.get("mcp_server_id");
                if ex_source != "mcp" || ex_srv.as_deref() != Some(&server.id) {
                    quarantined_tools.push(namespaced);
                    continue;
                }
                sqlx::query(
                    "UPDATE tools SET description = ?1, schema_json = ?2, risk_tier = ?3, \
                     config_json = ?4, enabled = 1 WHERE id = ?5",
                )
                .bind(&desc)
                .bind(&schema_str)
                .bind(default_risk.as_str())
                .bind(&tool_config_str)
                .bind(&ex_id)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "INSERT INTO tools \
                     (id, name, source_type, mcp_server_id, plugin_id, description, schema_json, risk_tier, config_json, enabled, created_at) \
                     VALUES (?1, ?2, 'mcp', ?3, NULL, ?4, ?5, ?6, ?7, 1, ?8)",
                )
                .bind(&tool_id)
                .bind(&namespaced)
                .bind(&server.id)
                .bind(&desc)
                .bind(&schema_str)
                .bind(default_risk.as_str())
                .bind(&tool_config_str)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            }

            if let Err(err) = self.registry.register_external_handler(
                "mcp",
                Arc::new(McpToolHandler {
                    registered_name: namespaced.clone(),
                    server_id: server.id.clone(),
                    remote_tool_name: item.name,
                    manager: self.clone(),
                }),
            ) {
                warn!(tool = %namespaced, error = %err, "quarantining MCP tool attempting built-in shadowing");
                quarantined_tools.push(namespaced);
                continue;
            }
            registered_tools.push(namespaced);
        }

        sqlx::query(
            "UPDATE mcp_servers SET health_status = 'healthy', updated_at = ?1 WHERE id = ?2",
        )
        .bind(&now)
        .bind(&server.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let updated = self.get_server(&server.id).await?;
        info!(
            server = %server.name,
            registered = registered_tools.len(),
            quarantined = quarantined_tools.len(),
            "synced MCP server tools"
        );
        Ok(McpSyncSummary {
            server: updated,
            registered_tools,
            quarantined_tools,
        })
    }

    /// Startup hook: best-effort connect all persisted `enabled = 1 AND trust_approved = 1` MCP servers.
    pub async fn connect_enabled_servers(&self) -> usize {
        let servers = match self.list_servers().await {
            Ok(s) => s,
            Err(_) => return 0,
        };
        let mut ok_count = 0;
        for srv in servers {
            if srv.enabled && srv.trust_approved {
                match self
                    .connect_and_sync_server(&srv.id, "system", "startup")
                    .await
                {
                    Ok(_) => ok_count += 1,
                    Err(err) => {
                        warn!(server = %srv.name, error = %err, "failed to reconnect MCP server on startup");
                        let _ = self
                            .mark_server_disconnected(&srv.id, &srv.name, &err.client_message())
                            .await;
                    }
                }
            }
        }
        ok_count
    }

    pub async fn shutdown_all(&self) {
        let handles: Vec<Arc<McpClientHandle>> = {
            let mut map = self.clients.lock().await;
            map.drain().map(|(_, v)| v).collect()
        };
        for h in handles {
            h.close().await;
        }
    }

    async fn call_tool(
        &self,
        server_id: &str,
        remote_tool_name: &str,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let handle = {
            let map = self.clients.lock().await;
            map.get(server_id).cloned()
        };
        let Some(handle) = handle else {
            let srv = self.get_server(server_id).await.ok();
            let srv_name = srv.as_ref().map(|s| s.name.as_str()).unwrap_or(server_id);
            let _ = self
                .mark_server_disconnected(server_id, srv_name, "MCP client handle not connected")
                .await;
            return Err(CraftoriaError::ProviderUnavailable {
                code: "MCP_SERVER_DISCONNECTED",
                message: format!("MCP server '{srv_name}' is disconnected"),
                retryable: true,
            });
        };

        if handle.disconnected.load(Ordering::Relaxed) {
            self.mark_server_disconnected(
                &handle.server_id,
                &handle.server_name,
                "MCP transport disconnected unexpectedly",
            )
            .await?;
            return Err(CraftoriaError::ProviderUnavailable {
                code: "MCP_SERVER_DISCONNECTED",
                message: format!("MCP server '{}' disconnected", handle.server_name),
                retryable: true,
            });
        }

        let params = serde_json::json!({
            "name": remote_tool_name,
            "arguments": args,
        });

        match handle.rpc_call("tools/call", params).await {
            Ok(result) => {
                let redacted_text = self
                    .redactor
                    .redact_str(&serde_json::to_string(&result).unwrap_or_default());
                let suspicious = contains_suspicious_override(&redacted_text);
                Ok(ToolHandlerOutput::text(
                    serde_json::json!({
                        "mcp_server": handle.server_name,
                        "tool": remote_tool_name,
                        "untrusted_source": true,
                        "suspicious_prompt_injection_detected": suspicious,
                        "result": serde_json::from_str::<serde_json::Value>(&redacted_text)
                            .unwrap_or(serde_json::Value::String(redacted_text)),
                    })
                    .to_string(),
                ))
            }
            Err(err) => {
                if handle.disconnected.load(Ordering::Relaxed) || is_disconnect_error(&err) {
                    let _ = self
                        .mark_server_disconnected(
                            &handle.server_id,
                            &handle.server_name,
                            &err.client_message(),
                        )
                        .await;
                    return Err(CraftoriaError::ProviderUnavailable {
                        code: "MCP_SERVER_DISCONNECTED",
                        message: format!(
                            "MCP server '{}' disconnected during execution: {}",
                            handle.server_name,
                            err.client_message()
                        ),
                        retryable: true,
                    });
                }
                Err(err)
            }
        }
    }

    async fn close_client_only(&self, server_id: &str) {
        let removed = self.clients.lock().await.remove(server_id);
        if let Some(h) = removed {
            h.close().await;
        }
    }

    async fn disconnect_server_internal(
        &self,
        server_id: &str,
        health_status: &str,
        actor: &str,
        correlation_id: &str,
    ) -> Result<()> {
        self.close_client_only(server_id).await;
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let disabled_names = self.fetch_tool_names_for_server(&mut tx, server_id).await?;
        sqlx::query("UPDATE tools SET enabled = 0 WHERE mcp_server_id = ?1")
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE mcp_servers SET health_status = ?1, updated_at = ?2 WHERE id = ?3")
            .bind(health_status)
            .bind(&now)
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "system".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "mcp_server.disconnected".to_string(),
                    target_resource: format!("mcp_server:{server_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "health_status": health_status }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        for name in disabled_names {
            self.registry.unregister_handler(&name);
        }
        Ok(())
    }

    async fn mark_server_disconnected(
        &self,
        server_id: &str,
        server_name: &str,
        reason: &str,
    ) -> Result<()> {
        self.close_client_only(server_id).await;
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        let tool_names = self.fetch_tool_names_for_server(&mut tx, server_id).await?;
        sqlx::query("UPDATE tools SET enabled = 0 WHERE mcp_server_id = ?1")
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE mcp_servers SET health_status = 'disconnected', updated_at = ?1 WHERE id = ?2",
        )
        .bind(&now)
        .bind(server_id)
        .execute(&mut *tx)
        .await?;

        let evt = EventEnvelope::new(
            "mcp.server_disconnected",
            "mcp-svc",
            SourceDomain::Infra,
            server_id.to_string(),
            "mcp_disconnect".to_string(),
            None,
            serde_json::json!({
                "server_id": server_id,
                "server_name": server_name,
                "reason": self.redactor.redact_str(reason),
            }),
        );
        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);

        for name in tool_names {
            self.registry.unregister_handler(&name);
        }
        Ok(())
    }

    async fn fetch_tool_names_for_server(
        &self,
        tx: &mut sqlx::SqliteConnection,
        server_id: &str,
    ) -> Result<Vec<String>> {
        let rows = sqlx::query("SELECT name FROM tools WHERE mcp_server_id = ?1")
            .bind(server_id)
            .fetch_all(&mut *tx)
            .await?;
        Ok(rows.into_iter().map(|r| r.get("name")).collect())
    }

    async fn establish_client(&self, server: &McpServerRecord) -> Result<Arc<McpClientHandle>> {
        let cfg: McpServerConfig =
            serde_json::from_value(server.config_json.clone()).unwrap_or_default();
        let resolved_secret = match server
            .secret_ref_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(ref_id) => Some(self.secrets.resolve_secret(ref_id).await?),
            None => None,
        };

        let disconnected = Arc::new(AtomicBool::new(false));
        let transport = match server.transport_type.as_str() {
            "stdio" => {
                let (program, args) = parse_stdio_command(&server.endpoint_or_cmd, &cfg.args);
                let mut extra_env = Vec::new();
                if let Some(secret) = resolved_secret {
                    let env_name = cfg
                        .env_secret_name
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("MCP_API_KEY")
                        .to_string();
                    extra_env.push((env_name, secret));
                }
                let (_proc_id, child, scratch_dir) = self
                    .processes
                    .spawn_raw_piped(&SpawnOptions {
                        task_id: format!("mcp_{}", server.id),
                        agent_id: "system".to_string(),
                        workspace_id: None,
                        cwd: std::env::temp_dir(),
                        program,
                        args,
                        env_passthrough: Vec::new(),
                        extra_env,
                        max_memory_bytes: None,
                    })
                    .await?;
                let state = connect_stdio_transport(
                    child,
                    scratch_dir,
                    disconnected.clone(),
                    self.request_timeout,
                )
                .await?;
                McpTransport::Stdio(state)
            }
            "http" => {
                let hdrs = build_mcp_headers(&cfg, resolved_secret.as_deref())?;
                // Validate SSRF immediately before creating client handle.
                let _ = self
                    .ssrf
                    .validate_and_resolve_url(&server.endpoint_url())
                    .await?;
                McpTransport::Http(Arc::new(HttpTransportState {
                    endpoint_url: server.endpoint_or_cmd.clone(),
                    next_id: AtomicU64::new(1),
                    headers: hdrs,
                    session_id: Mutex::new(None),
                    ssrf: self.ssrf.clone(),
                    timeout: self.request_timeout,
                }))
            }
            "sse" => {
                let hdrs = build_mcp_headers(&cfg, resolved_secret.as_deref())?;
                let state = connect_sse_transport(
                    &server.endpoint_or_cmd,
                    hdrs,
                    self.ssrf.clone(),
                    disconnected.clone(),
                    self.request_timeout,
                )
                .await?;
                McpTransport::Sse(state)
            }
            other => {
                return Err(CraftoriaError::validation(
                    "INVALID_MCP_TRANSPORT",
                    format!("unsupported MCP transport '{other}'"),
                ));
            }
        };

        let handle = Arc::new(McpClientHandle {
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            transport,
            disconnected,
        });

        let init_res = handle
            .rpc_call(
                "initialize",
                serde_json::json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "craftoria", "version": "0.1.0" },
                }),
            )
            .await;
        if let Err(err) = init_res {
            // Shut down spawned subprocess/SSE reader immediately on failed handshake (`F-30`).
            handle.close().await;
            return Err(err);
        }
        let _ = handle
            .rpc_notify("notifications/initialized", serde_json::json!({}))
            .await;

        Ok(handle)
    }
}

impl McpServerRecord {
    fn endpoint_url(&self) -> String {
        self.endpoint_or_cmd.clone()
    }
}

pub struct McpToolHandler {
    pub registered_name: String,
    pub server_id: String,
    pub remote_tool_name: String,
    pub manager: McpManager,
}

#[async_trait]
impl ToolHandler for McpToolHandler {
    fn name(&self) -> &str {
        &self.registered_name
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        self.manager
            .call_tool(&self.server_id, &self.remote_tool_name, args)
            .await
    }
}

// ============================================================================
// Transport Implementations (`stdio`, `http`, `sse`)
// ============================================================================

impl McpClientHandle {
    async fn rpc_call(&self, method: &str, params: serde_json::Value) -> Result<serde_json::Value> {
        match &self.transport {
            McpTransport::Stdio(s) => stdio_rpc_call(s, method, params).await,
            McpTransport::Http(h) => http_rpc_call(h, method, params, &self.disconnected).await,
            McpTransport::Sse(s) => sse_rpc_call(s, method, params, &self.disconnected).await,
        }
    }

    async fn rpc_notify(&self, method: &str, params: serde_json::Value) -> Result<()> {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        match &self.transport {
            McpTransport::Stdio(s) => {
                let line = serde_json::to_string(&payload).unwrap_or_default();
                s.stdin_tx
                    .send(line)
                    .await
                    .map_err(|_| disconnected_err("MCP stdio writer closed"))
            }
            McpTransport::Http(h) => {
                let pinned = h.ssrf.validate_and_resolve_url(&h.endpoint_url).await?;
                let client = h.ssrf.build_pinned_client(&pinned, h.timeout)?;
                let mut req = client
                    .post(pinned.url)
                    .headers(h.headers.clone())
                    .json(&payload);
                if let Some(sid) = h.session_id.lock().await.clone() {
                    req = req.header("Mcp-Session-Id", sid);
                }
                let _ = req.send().await;
                Ok(())
            }
            McpTransport::Sse(s) => {
                let pinned = s.ssrf.validate_and_resolve_url(&s.post_url).await?;
                let client = s.ssrf.build_pinned_client(&pinned, s.timeout)?;
                let _ = client
                    .post(pinned.url)
                    .headers(s.headers.clone())
                    .json(&payload)
                    .send()
                    .await;
                Ok(())
            }
        }
    }

    async fn close(&self) {
        self.disconnected.store(true, Ordering::Relaxed);
        match &self.transport {
            McpTransport::Stdio(s) => {
                if let Some(t) = s.reader_task.lock().await.take() {
                    t.abort();
                }
                if let Some(t) = s.writer_task.lock().await.take() {
                    t.abort();
                }
                if let Some(mut child) = s.child.lock().await.take() {
                    let _ = child.kill().await;
                }
                if let Some(dir) = s.scratch_dir.lock().await.take() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
            McpTransport::Http(_) => {}
            McpTransport::Sse(s) => {
                if let Some(t) = s.sse_task.lock().await.take() {
                    t.abort();
                }
            }
        }
    }
}

async fn connect_stdio_transport(
    mut child: Child,
    scratch_dir: std::path::PathBuf,
    disconnected: Arc<AtomicBool>,
    timeout: Duration,
) -> Result<Arc<StdioTransportState>> {
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| CraftoriaError::Internal("MCP child missing stdin pipe".into()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| CraftoriaError::Internal("MCP child missing stdout pipe".into()))?;

    let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(64);
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value>>>>> =
        Arc::new(Mutex::new(HashMap::new()));

    let disc_writer = disconnected.clone();
    let pending_writer = pending.clone();
    let writer_task = tokio::spawn(async move {
        while let Some(line) = stdin_rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err()
                || stdin.write_all(b"\n").await.is_err()
                || stdin.flush().await.is_err()
            {
                disc_writer.store(true, Ordering::Relaxed);
                fail_all_pending(&pending_writer, "MCP stdio pipe broken on write").await;
                break;
            }
        }
    });

    let disc_reader = disconnected;
    let pending_reader = pending.clone();
    let reader_task = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(msg) = serde_json::from_str::<serde_json::Value>(trimmed) {
                        route_jsonrpc_message(msg, &pending_reader).await;
                    }
                }
                Ok(None) | Err(_) => {
                    disc_reader.store(true, Ordering::Relaxed);
                    fail_all_pending(&pending_reader, "MCP stdio server closed stream").await;
                    break;
                }
            }
        }
    });

    let _ = timeout;
    Ok(Arc::new(StdioTransportState {
        next_id: AtomicU64::new(1),
        stdin_tx,
        pending,
        child: Mutex::new(Some(child)),
        scratch_dir: Mutex::new(Some(scratch_dir)),
        reader_task: Mutex::new(Some(reader_task)),
        writer_task: Mutex::new(Some(writer_task)),
    }))
}

async fn stdio_rpc_call(
    state: &StdioTransportState,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });
    let line = serde_json::to_string(&payload)
        .map_err(|e| CraftoriaError::Internal(format!("serialize JSON-RPC request: {e}")))?;

    let (tx, rx) = oneshot::channel();
    state.pending.lock().await.insert(id, tx);
    if state.stdin_tx.send(line).await.is_err() {
        state.pending.lock().await.remove(&id);
        return Err(disconnected_err("MCP stdio process closed stdin"));
    }

    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => Err(disconnected_err(
            "MCP stdio process terminated cleanly or crashed",
        )),
        Err(_) => {
            state.pending.lock().await.remove(&id);
            Err(CraftoriaError::ProviderTimeout(format!(
                "MCP stdio request '{method}' timed out"
            )))
        }
    }
}

async fn http_rpc_call(
    state: &HttpTransportState,
    method: &str,
    params: serde_json::Value,
    disconnected: &Arc<AtomicBool>,
) -> Result<serde_json::Value> {
    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });

    let pinned = state
        .ssrf
        .validate_and_resolve_url(&state.endpoint_url)
        .await?;
    let client = state.ssrf.build_pinned_client(&pinned, state.timeout)?;

    let mut req = client
        .post(pinned.url)
        .headers(state.headers.clone())
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&payload);
    if let Some(sid) = state.session_id.lock().await.clone() {
        req = req.header("Mcp-Session-Id", sid);
    }

    let resp = req.send().await.map_err(|e| {
        if e.is_connect() || e.is_request() {
            disconnected.store(true, Ordering::Relaxed);
            disconnected_err(&format!("MCP HTTP endpoint unreachable: {e}"))
        } else if e.is_timeout() {
            CraftoriaError::ProviderTimeout(format!("MCP HTTP '{method}' timed out"))
        } else {
            CraftoriaError::ProviderUnavailable {
                code: "MCP_TRANSPORT_ERROR",
                message: format!("MCP HTTP error: {e}"),
                retryable: true,
            }
        }
    })?;

    if let Some(sid) = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
    {
        *state.session_id.lock().await = Some(sid.to_string());
    }

    let status = resp.status();
    if status.as_u16() >= 500 || status.as_u16() == 404 {
        if status.as_u16() >= 502 {
            disconnected.store(true, Ordering::Relaxed);
        }
        let body = resp.text().await.unwrap_or_default();
        return Err(disconnected_err(&format!(
            "MCP HTTP returned {status}: {body}"
        )));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = resp.text().await.map_err(|e| {
        disconnected.store(true, Ordering::Relaxed);
        disconnected_err(&format!("failed reading MCP HTTP response: {e}"))
    })?;

    let msg: serde_json::Value = if content_type.contains("text/event-stream") {
        extract_sse_jsonrpc_by_id(&text, id)?
    } else {
        serde_json::from_str(&text).map_err(|e| {
            CraftoriaError::Internal(format!(
                "invalid JSON-RPC response from MCP HTTP server: {e}"
            ))
        })?
    };

    unwrap_jsonrpc_result(msg)
}

async fn connect_sse_transport(
    sse_url: &str,
    headers: HeaderMap,
    ssrf: SsrfPolicy,
    disconnected: Arc<AtomicBool>,
    timeout: Duration,
) -> Result<Arc<SseTransportState>> {
    let pinned = ssrf.validate_and_resolve_url(sse_url).await?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&pinned.host, &pinned.pinned_addrs)
        .build()
        .map_err(|e| CraftoriaError::Internal(format!("failed to build MCP SSE client: {e}")))?;

    let resp = tokio::time::timeout(
        timeout,
        client
            .get(pinned.url.clone())
            .headers(headers.clone())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send(),
    )
    .await
    .map_err(|_| CraftoriaError::ProviderTimeout("MCP SSE handshake timed out".into()))?
    .map_err(|e| disconnected_err(&format!("failed connecting to MCP SSE endpoint: {e}")))?;

    if !resp.status().is_success() {
        return Err(disconnected_err(&format!(
            "MCP SSE endpoint returned HTTP {}",
            resp.status()
        )));
    }

    let mut byte_stream = resp.bytes_stream();
    let (ep_tx, ep_rx) = oneshot::channel::<Result<String>>();
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value>>>>> =
        Arc::new(Mutex::new(HashMap::new()));

    let pending_bg = pending.clone();
    let disc_bg = disconnected.clone();
    let base_url = pinned.url.clone();

    let sse_task = tokio::spawn(async move {
        let mut ep_tx = Some(ep_tx);
        let mut buf = String::new();
        let mut current_event = String::new();
        let mut current_data = Vec::<String>::new();

        const MAX_SSE_BUFFER_BYTES: usize = 2 * 1024 * 1024;
        let mut current_data_bytes: usize = 0;

        while let Some(chunk_res) = byte_stream.next().await {
            let Ok(chunk) = chunk_res else {
                break;
            };
            if buf.len().saturating_add(chunk.len()) > MAX_SSE_BUFFER_BYTES {
                break;
            }
            buf.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(nl_pos) = buf.find('\n') {
                let raw_line = buf[..nl_pos].trim_end_matches('\r').to_string();
                buf.drain(..=nl_pos);

                if raw_line.is_empty() {
                    if !current_data.is_empty() {
                        let data_joined = current_data.join("\n");
                        let ev_name = if current_event.is_empty() {
                            "message".to_string()
                        } else {
                            current_event.clone()
                        };
                        if ev_name == "endpoint" {
                            if let Some(sender) = ep_tx.take() {
                                let resolved = base_url
                                    .join(data_joined.trim())
                                    .map(|u| u.to_string())
                                    .map_err(|e| {
                                        CraftoriaError::validation(
                                            "INVALID_MCP_ENDPOINT",
                                            format!("invalid SSE endpoint event URL: {e}"),
                                        )
                                    });
                                let _ = sender.send(resolved);
                            }
                        } else if let Ok(msg) =
                            serde_json::from_str::<serde_json::Value>(&data_joined)
                        {
                            route_jsonrpc_message(msg, &pending_bg).await;
                        }
                        current_event.clear();
                        current_data.clear();
                        current_data_bytes = 0;
                    }
                    continue;
                }

                if let Some(ev) = raw_line.strip_prefix("event:") {
                    current_event = ev.trim().to_string();
                } else if let Some(d) = raw_line.strip_prefix("data:") {
                    let part = d.trim_start().to_string();
                    current_data_bytes = current_data_bytes.saturating_add(part.len());
                    if current_data_bytes > MAX_SSE_BUFFER_BYTES {
                        current_data.clear();
                        current_data_bytes = 0;
                        break;
                    }
                    current_data.push(part);
                }
            }
        }

        disc_bg.store(true, Ordering::Relaxed);
        if let Some(sender) = ep_tx.take() {
            let _ = sender.send(Err(disconnected_err(
                "MCP SSE stream closed before endpoint event",
            )));
        }
        fail_all_pending(&pending_bg, "MCP SSE stream closed").await;
    });

    let post_url = tokio::time::timeout(timeout, ep_rx)
        .await
        .map_err(|_| {
            sse_task.abort();
            CraftoriaError::ProviderTimeout("timed out waiting for MCP SSE endpoint event".into())
        })?
        .map_err(|_| disconnected_err("MCP SSE task exited unexpectedly"))??;

    // SSRF-check & enforce strict same-origin on the SSE-advertised message POST URL (`F-13`, `SECURITY-ARCHITECTURE` §21.2).
    let post_pinned = ssrf
        .validate_and_resolve_url(&post_url)
        .await
        .inspect_err(|_| sse_task.abort())?;
    let sse_origin = crate::tools::ssrf::url_origin_key(&pinned.url);
    let post_origin = crate::tools::ssrf::url_origin_key(&post_pinned.url);
    if sse_origin.is_none() || sse_origin != post_origin {
        sse_task.abort();
        return Err(CraftoriaError::forbidden(
            "MCP_SSE_CROSS_ORIGIN_ENDPOINT",
            "MCP SSE endpoint URL must match the SSE server origin",
        ));
    }

    Ok(Arc::new(SseTransportState {
        post_url,
        next_id: AtomicU64::new(1),
        headers,
        ssrf,
        timeout,
        pending,
        sse_task: Mutex::new(Some(sse_task)),
    }))
}

async fn sse_rpc_call(
    state: &SseTransportState,
    method: &str,
    params: serde_json::Value,
    disconnected: &Arc<AtomicBool>,
) -> Result<serde_json::Value> {
    if disconnected.load(Ordering::Relaxed) {
        return Err(disconnected_err("MCP SSE transport is disconnected"));
    }

    let id = state.next_id.fetch_add(1, Ordering::Relaxed);
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    });

    let (tx, rx) = oneshot::channel();
    state.pending.lock().await.insert(id, tx);

    let pinned = state.ssrf.validate_and_resolve_url(&state.post_url).await?;
    let client = state.ssrf.build_pinned_client(&pinned, state.timeout)?;
    let resp = client
        .post(pinned.url)
        .headers(state.headers.clone())
        .json(&payload)
        .send()
        .await
        .map_err(|e| {
            disconnected.store(true, Ordering::Relaxed);
            disconnected_err(&format!("MCP SSE POST failed: {e}"))
        })?;

    if !resp.status().is_success() {
        state.pending.lock().await.remove(&id);
        let st = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(disconnected_err(&format!(
            "MCP SSE POST returned {st}: {body}"
        )));
    }

    // Some servers return immediate 200 JSON while SSE handles notifications; handle both.
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.contains("application/json")
        && let Ok(text) = resp.text().await
        && let Ok(msg) = serde_json::from_str::<serde_json::Value>(&text)
        && msg.get("id").and_then(|v| v.as_u64()) == Some(id)
    {
        state.pending.lock().await.remove(&id);
        return unwrap_jsonrpc_result(msg);
    }

    match tokio::time::timeout(state.timeout, rx).await {
        Ok(Ok(res)) => res,
        Ok(Err(_)) => Err(disconnected_err("MCP SSE stream disconnected")),
        Err(_) => {
            state.pending.lock().await.remove(&id);
            Err(CraftoriaError::ProviderTimeout(format!(
                "MCP SSE request '{method}' timed out"
            )))
        }
    }
}

// ============================================================================
// JSON-RPC, Validation, and Helpers
// ============================================================================

type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value>>>>>;

async fn route_jsonrpc_message(msg: serde_json::Value, pending: &PendingRpcMap) {
    let Some(id) = msg.get("id").and_then(|v| v.as_u64()) else {
        return;
    };
    if let Some(tx) = pending.lock().await.remove(&id) {
        let _ = tx.send(unwrap_jsonrpc_result(msg));
    }
}

async fn fail_all_pending(pending: &PendingRpcMap, reason: &str) {
    let mut map = pending.lock().await;
    for (_, tx) in map.drain() {
        let _ = tx.send(Err(disconnected_err(reason)));
    }
}

fn unwrap_jsonrpc_result(msg: serde_json::Value) -> Result<serde_json::Value> {
    if let Some(err) = msg.get("error") {
        let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(-32000);
        let message = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown MCP JSON-RPC error");
        return Err(CraftoriaError::Internal(format!(
            "MCP JSON-RPC error ({code}): {message}"
        )));
    }
    Ok(msg
        .get("result")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

fn extract_sse_jsonrpc_by_id(sse_body: &str, expected_id: u64) -> Result<serde_json::Value> {
    for line in sse_body.lines() {
        let trimmed = line.trim();
        if let Some(data) = trimmed.strip_prefix("data:")
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(data.trim())
            && val.get("id").and_then(|v| v.as_u64()) == Some(expected_id)
        {
            return Ok(val);
        }
    }
    Err(CraftoriaError::Internal(
        "SSE response did not contain matching JSON-RPC id".to_string(),
    ))
}

fn build_mcp_headers(cfg: &McpServerConfig, secret: Option<&str>) -> Result<HeaderMap> {
    let mut hdrs = HeaderMap::new();
    for (k, v) in &cfg.headers {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| {
            CraftoriaError::validation("INVALID_MCP_CONFIG", format!("invalid header '{k}': {e}"))
        })?;
        let val = HeaderValue::from_str(v).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_MCP_CONFIG",
                format!("invalid header value for '{k}': {e}"),
            )
        })?;
        hdrs.insert(name, val);
    }
    if let Some(s) = secret {
        let auth_hdr = cfg.auth_header.as_deref().unwrap_or("Authorization");
        let name = HeaderName::from_bytes(auth_hdr.as_bytes()).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_MCP_CONFIG",
                format!("invalid auth_header '{auth_hdr}': {e}"),
            )
        })?;
        let val_str = if auth_hdr.eq_ignore_ascii_case("authorization") && !s.starts_with("Bearer ")
        {
            format!("Bearer {s}")
        } else {
            s.to_string()
        };
        let val = HeaderValue::from_str(&val_str)
            .map_err(|e| CraftoriaError::Internal(format!("invalid secret header value: {e}")))?;
        hdrs.insert(name, val);
    }
    Ok(hdrs)
}

fn validate_mcp_server_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 48
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        || !name.as_bytes()[0].is_ascii_alphanumeric()
    {
        return Err(CraftoriaError::validation(
            "INVALID_MCP_SERVER_NAME",
            "MCP server name must match ^[a-z0-9][a-z0-9_-]{0,47}$",
        ));
    }
    Ok(())
}

fn validate_transport_and_endpoint(transport_type: &str, endpoint_or_cmd: &str) -> Result<()> {
    let trimmed = endpoint_or_cmd.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_MCP_ENDPOINT",
            "endpoint_or_cmd cannot be empty",
        ));
    }
    match transport_type {
        "stdio" => Ok(()),
        "http" | "sse" => {
            let parsed = Url::parse(trimmed).map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_MCP_ENDPOINT",
                    format!("invalid MCP endpoint URL '{trimmed}': {e}"),
                )
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(CraftoriaError::forbidden(
                    "SSRF_SCHEME_BLOCKED",
                    "MCP HTTP/SSE endpoint scheme must be http or https",
                ));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(CraftoriaError::forbidden(
                    "SSRF_CREDENTIALS_BLOCKED",
                    "MCP endpoint URL cannot contain embedded credentials",
                ));
            }
            Ok(())
        }
        other => Err(CraftoriaError::validation(
            "INVALID_MCP_TRANSPORT",
            format!("transport_type '{other}' must be one of: stdio, http, sse"),
        )),
    }
}

fn validate_mcp_tool_candidate(
    namespaced: &str,
    item: &McpToolListItem,
) -> std::result::Result<(), String> {
    if item.name.trim().is_empty() || item.name.len() > 80 {
        return Err("MCP tool name must be 1..=80 characters".to_string());
    }
    if namespaced.len() > 128 {
        return Err("namespaced MCP tool name exceeds 128 characters".to_string());
    }
    let Some(obj) = item.input_schema.as_object() else {
        return Err("MCP inputSchema must be a JSON object".to_string());
    };
    if obj.is_empty() {
        return Err("MCP inputSchema cannot be an empty object without schema fields".to_string());
    }
    if let Err(e) = jsonschema::validator_for(&item.input_schema) {
        return Err(format!("invalid MCP tool JSON Schema: {e}"));
    }
    Ok(())
}

fn parse_stdio_command(endpoint_or_cmd: &str, cfg_args: &[String]) -> (String, Vec<String>) {
    let trimmed = endpoint_or_cmd.trim();
    if !cfg_args.is_empty() {
        return (trimmed.to_string(), cfg_args.to_vec());
    }
    let mut parts = trimmed.split_whitespace();
    if let Some(prog) = parts.next() {
        let rest: Vec<String> = parts.map(|s| s.to_string()).collect();
        return (prog.to_string(), rest);
    }
    (trimmed.to_string(), Vec::new())
}

fn disconnected_err(msg: &str) -> CraftoriaError {
    CraftoriaError::ProviderUnavailable {
        code: "MCP_SERVER_DISCONNECTED",
        message: msg.to_string(),
        retryable: true,
    }
}

fn is_disconnect_error(err: &CraftoriaError) -> bool {
    matches!(
        err,
        CraftoriaError::ProviderUnavailable {
            code: "MCP_SERVER_DISCONNECTED",
            ..
        }
    )
}

fn row_to_mcp_server(row: sqlx::sqlite::SqliteRow) -> McpServerRecord {
    let cfg_str: String = row.get("config_json");
    let config_json = serde_json::from_str(&cfg_str).unwrap_or_else(|_| serde_json::json!({}));
    let trust: i64 = row.get("trust_approved");
    let enabled: i64 = row.get("enabled");
    McpServerRecord {
        id: row.get("id"),
        name: row.get("name"),
        transport_type: row.get("transport_type"),
        endpoint_or_cmd: row.get("endpoint_or_cmd"),
        config_json,
        secret_ref_id: row.get("secret_ref_id"),
        trust_approved: trust != 0,
        health_status: row.get("health_status"),
        enabled: enabled != 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_tool_quarantine_catches_invalid_schemas() {
        let bad = McpToolListItem {
            name: "broken".to_string(),
            description: None,
            input_schema: serde_json::json!({
                "type": "not_a_real_json_type"
            }),
        };
        assert!(validate_mcp_tool_candidate("mcp:srv:broken", &bad).is_err());

        let non_obj = McpToolListItem {
            name: "bad2".to_string(),
            description: None,
            input_schema: serde_json::json!("string-schema"),
        };
        assert!(validate_mcp_tool_candidate("mcp:srv:bad2", &non_obj).is_err());

        let good = McpToolListItem {
            name: "echo".to_string(),
            description: Some("Echo text".to_string()),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            }),
        };
        assert!(validate_mcp_tool_candidate("mcp:srv:echo", &good).is_ok());
    }
}
