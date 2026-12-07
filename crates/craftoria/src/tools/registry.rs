use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::RiskTier;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::{PermissionEvaluator, PermissionProfileRecord};
use crate::storage::Database;

/// Reserved built-in tool names that external (`custom`, `mcp`, `plugin`) tools may never shadow (`AC-D1-001`).
pub const BUILTIN_TOOL_NAMES: &[&str] = &[
    "read_file",
    "list_dir",
    "write_file",
    "edit_file",
    "search_files",
    "move_file",
    "delete_file",
    "ask_user",
    "update_plan",
    "terminal",
    "process_spawn",
    "process_list",
    "process_output",
    "process_input",
    "process_kill",
    "web_fetch",
    "web_search",
    "browser_navigate",
    "browser_interact",
    "browser_extract",
    "browser_screenshot",
    "browser_close",
    "discover_tools",
    "skill_discover",
    "skill_load",
    "skill_unload",
    "skill_read_resource",
    "propose_skill",
    "delegate_task",
    "delegate_parallel",
    "send_agent_message",
    "list_subagents",
    "git_status",
    "git_diff",
    "git_log",
    "git_branch",
    "git_stage",
    "git_commit",
    "git_push",
    "git_reset",
    "patch_file",
    "save_artifact",
    "analyze_image",
    "generate_image",
    "transcribe_audio",
    "text_to_speech",
    "process_document",
    "plugin_exec",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub id: String,
    pub name: String,
    pub source_type: String,
    pub description: String,
    pub schema_json: serde_json::Value,
    pub risk_tier: RiskTier,
    pub is_read_only: bool,
    pub is_untrusted_output: bool,
    pub enabled: bool,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub mcp_server_id: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
}

/// Compact tool schema passed to `ModelAdapter` (`D10`, `M7`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpecForModel {
    pub name: String,
    pub description: String,
    pub parameters_schema: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct ToolContext {
    pub task_id: String,
    pub agent_id: String,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_root: Option<PathBuf>,
    pub correlation_id: String,
}

#[derive(Debug, Clone)]
pub struct ToolHandlerOutput {
    pub content: String,
    pub control_signal: Option<crate::tools::executor::ToolControlSignal>,
}

impl ToolHandlerOutput {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            control_signal: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionRecord {
    pub id: String,
    pub task_id: String,
    pub agent_id: String,
    pub tool_id: String,
    pub args_redacted_json: serde_json::Value,
    pub output_redacted: Option<String>,
    pub error_text: Option<String>,
    pub status: String,
    pub duration_ms: Option<i64>,
    pub correlation_id: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisterToolInput {
    pub name: String,
    pub source_type: String,
    pub description: String,
    pub schema_json: serde_json::Value,
    pub risk_tier: RiskTier,
    pub is_read_only: bool,
    pub is_untrusted_output: bool,
}

#[derive(Debug, Clone)]
pub struct RegisterToolExtendedInput {
    pub name: String,
    pub source_type: String,
    pub description: String,
    pub schema_json: serde_json::Value,
    pub risk_tier: RiskTier,
    pub config_json: serde_json::Value,
    pub mcp_server_id: Option<String>,
    pub plugin_id: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateToolInput {
    pub enabled: Option<bool>,
    pub risk_tier: Option<RiskTier>,
    pub description: Option<String>,
    pub schema_json: Option<serde_json::Value>,
    pub config_json: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct ToolDiscoveryFilter {
    pub query: Option<String>,
    pub category: Option<String>,
    pub source_type: Option<String>,
    pub tag: Option<String>,
}

#[async_trait]
pub trait ToolHandler: Send + Sync {
    fn name(&self) -> &str;
    fn is_builtin(&self) -> bool {
        false
    }
    /// Optional per-tool timeout override for long-running built-ins like `delegate_task` (`F-08`).
    fn execution_timeout(&self) -> Option<std::time::Duration> {
        None
    }
    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput>;
    /// Cooperative cancellation entry point used by `ToolExecutor` (`F-08`).
    async fn execute_cancellable(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Result<ToolHandlerOutput> {
        self.execute(ctx, args).await
    }
}

/// Centralized `D1` / `D10` / `M7` Tool Registry pairing persisted SQLite `tools` metadata
/// with runtime `ToolHandler` implementations and JSON Schema argument validation.
#[derive(Clone)]
pub struct ToolRegistry {
    db: Database,
    handlers: Arc<RwLock<HashMap<String, Arc<dyn ToolHandler>>>>,
    permissions: PermissionEvaluator,
}

impl ToolRegistry {
    pub fn new(db: Database, permissions: PermissionEvaluator) -> Self {
        Self {
            db,
            handlers: Arc::new(RwLock::new(HashMap::new())),
            permissions,
        }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn permissions(&self) -> &PermissionEvaluator {
        &self.permissions
    }

    /// Register a runtime handler in memory, refusing non-built-in attempts to shadow built-in tools (`AC-D1-001`).
    pub fn try_register_handler(&self, handler: Arc<dyn ToolHandler>) -> Result<()> {
        let name = handler.name().to_string();
        let mut guard = self.handlers.write().expect("tool handler lock poisoned");
        if !handler.is_builtin() {
            if BUILTIN_TOOL_NAMES.contains(&name.as_str()) {
                return Err(CraftoriaError::forbidden(
                    "BUILTIN_SHADOWING_FORBIDDEN",
                    format!("tool name '{name}' is reserved for a built-in tool"),
                ));
            }
            if let Some(existing) = guard.get(&name)
                && existing.is_builtin()
            {
                return Err(CraftoriaError::forbidden(
                    "BUILTIN_SHADOWING_FORBIDDEN",
                    format!("tool name '{name}' is owned by a built-in tool"),
                ));
            }
        }
        guard.insert(name, handler);
        Ok(())
    }

    pub fn register_handler(&self, handler: Arc<dyn ToolHandler>) {
        if let Err(err) = self.try_register_handler(handler) {
            tracing::warn!(error = %err, "refused in-memory tool handler registration");
        }
    }

    /// Register an external (`custom`, `mcp`, `plugin`) runtime handler with explicit anti-shadowing enforcement (`AC-D1-001`).
    pub fn register_external_handler(
        &self,
        source_type: &str,
        handler: Arc<dyn ToolHandler>,
    ) -> Result<()> {
        let name = handler.name();
        if source_type != "builtin" {
            if BUILTIN_TOOL_NAMES.contains(&name) {
                return Err(CraftoriaError::forbidden(
                    "BUILTIN_SHADOWING_FORBIDDEN",
                    format!("tool name '{name}' is reserved for a built-in tool"),
                ));
            }
            let guard = self.handlers.read().expect("tool handler lock poisoned");
            if let Some(existing) = guard.get(name)
                && existing.is_builtin()
            {
                return Err(CraftoriaError::forbidden(
                    "BUILTIN_SHADOWING_FORBIDDEN",
                    format!("tool name '{name}' is owned by a built-in tool"),
                ));
            }
        }
        self.try_register_handler(handler)
    }

    pub fn unregister_handler(&self, name: &str) {
        if BUILTIN_TOOL_NAMES.contains(&name) {
            tracing::warn!(tool = %name, "refused to unregister built-in tool handler");
            return;
        }
        let mut guard = self.handlers.write().expect("tool handler lock poisoned");
        if guard.get(name).is_some_and(|h| h.is_builtin()) {
            tracing::warn!(tool = %name, "refused to unregister built-in tool handler");
            return;
        }
        guard.remove(name);
    }

    pub fn get_handler(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        let guard = self.handlers.read().expect("tool handler lock poisoned");
        guard.get(name).cloned()
    }

    /// Persist a new tool definition after validating its JSON Schema (`M7`) and anti-shadowing rules (`D1`).
    pub async fn register_tool(
        &self,
        input: RegisterToolInput,
        handler: Option<Arc<dyn ToolHandler>>,
    ) -> Result<ToolDefinition> {
        let config_json = serde_json::json!({
            "read_only": input.is_read_only,
            "untrusted_output": input.is_untrusted_output,
        });
        self.register_tool_extended(
            RegisterToolExtendedInput {
                name: input.name,
                source_type: input.source_type,
                description: input.description,
                schema_json: input.schema_json,
                risk_tier: input.risk_tier,
                config_json,
                mcp_server_id: None,
                plugin_id: None,
                enabled: true,
            },
            handler,
        )
        .await
    }

    /// Extended tool registration supporting full `config_json` (`D8` custom tools, `D1`).
    pub async fn register_tool_extended(
        &self,
        input: RegisterToolExtendedInput,
        handler: Option<Arc<dyn ToolHandler>>,
    ) -> Result<ToolDefinition> {
        let name = input.name.trim().to_string();
        validate_tool_name(&name)?;
        if !matches!(
            input.source_type.as_str(),
            "builtin" | "custom" | "mcp" | "plugin"
        ) {
            return Err(CraftoriaError::validation(
                "INVALID_SOURCE_TYPE",
                format!(
                    "source_type '{}' must be builtin, custom, mcp, or plugin",
                    input.source_type
                ),
            ));
        }

        // Anti-shadowing guard (`AC-D1-001`): external/custom tools can never overwrite or shadow built-ins.
        if input.source_type != "builtin" && BUILTIN_TOOL_NAMES.contains(&name.as_str()) {
            return Err(CraftoriaError::forbidden(
                "BUILTIN_SHADOWING_FORBIDDEN",
                format!("tool name '{name}' is reserved for a built-in tool"),
            ));
        }

        // Reject malformed or non-object schemas (`M7`).
        validate_tool_schema(&name, &input.schema_json)?;

        let id = format!("tl_{}", new_id());
        let now = now_utc_iso();
        let schema_str = serde_json::to_string(&input.schema_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize tool schema: {e}")))?;
        let config_str = serde_json::to_string(&input.config_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize tool config: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        if input.source_type != "builtin" {
            let clash = sqlx::query("SELECT source_type FROM tools WHERE name = ?1")
                .bind(&name)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(row) = clash {
                let existing_src: String = row.get("source_type");
                if existing_src == "builtin" {
                    return Err(CraftoriaError::forbidden(
                        "BUILTIN_SHADOWING_FORBIDDEN",
                        format!("tool name '{name}' is owned by a built-in tool"),
                    ));
                }
            }
        }

        let res = sqlx::query(
            r#"
            INSERT INTO tools (
                id, name, source_type, mcp_server_id, plugin_id, description,
                schema_json, risk_tier, config_json, enabled, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&name)
        .bind(&input.source_type)
        .bind(&input.mcp_server_id)
        .bind(&input.plugin_id)
        .bind(&input.description)
        .bind(&schema_str)
        .bind(input.risk_tier.as_str())
        .bind(&config_str)
        .bind(if input.enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "TOOL_NAME_CONFLICT",
                format!("tool '{name}' already exists"),
            ));
        }
        res?;
        tx.commit().await?;

        if let Some(h) = handler {
            if input.source_type == "builtin" {
                self.try_register_handler(h)?;
            } else {
                self.register_external_handler(&input.source_type, h)?;
            }
        }

        self.get_by_id(&id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("newly inserted tool vanished".to_string()))
    }

    pub async fn get_by_id(&self, id: &str) -> Result<Option<ToolDefinition>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, source_type, mcp_server_id, description, schema_json, risk_tier, config_json, enabled
            FROM tools
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_tool_def))
    }

    pub async fn get_by_name(&self, name: &str) -> Result<Option<ToolDefinition>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, source_type, mcp_server_id, description, schema_json, risk_tier, config_json, enabled
            FROM tools
            WHERE name = ?
            "#,
        )
        .bind(name)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_tool_def))
    }

    /// Update tool enablement, risk_tier, schema, or config (`PATCH /api/v1/tools/{id}`).
    ///
    /// Security invariant: `prohibited` tools cannot have their `risk_tier` lowered.
    pub async fn update_tool(
        &self,
        id: &str,
        actor: &str,
        correlation_id: &str,
        audit: &AuditLogger,
        input: UpdateToolInput,
    ) -> Result<ToolDefinition> {
        let existing = self.get_by_id(id).await?.ok_or_else(|| {
            CraftoriaError::not_found("TOOL_NOT_FOUND", format!("tool '{id}' not found"))
        })?;

        if existing.risk_tier == RiskTier::Prohibited
            && let Some(new_risk) = input.risk_tier
            && new_risk != RiskTier::Prohibited
        {
            let _ = audit
                .record(AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "tool.risk_downgrade_denied".to_string(),
                    target_resource: format!("tool:{}", existing.name),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "tool_id": id,
                        "attempted_risk_tier": new_risk.as_str(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;
            return Err(CraftoriaError::forbidden(
                "PROHIBITED_TOOL_IMMUTABLE",
                format!(
                    "cannot lower risk_tier on prohibited tool '{}'",
                    existing.name
                ),
            ));
        }

        let new_enabled = input.enabled.unwrap_or(existing.enabled);
        let new_risk = input.risk_tier.unwrap_or(existing.risk_tier);
        let new_desc = input
            .description
            .unwrap_or_else(|| existing.description.clone());
        let new_schema = match input.schema_json {
            Some(s) => {
                validate_tool_schema(&existing.name, &s)?;
                s
            }
            None => existing.schema_json.clone(),
        };
        let new_config = input
            .config_json
            .unwrap_or_else(|| existing.config_json.clone());

        let schema_str = serde_json::to_string(&new_schema)
            .map_err(|e| CraftoriaError::Internal(format!("serialize schema_json: {e}")))?;
        let config_str = serde_json::to_string(&new_config)
            .map_err(|e| CraftoriaError::Internal(format!("serialize config_json: {e}")))?;

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE tools SET enabled = ?1, risk_tier = ?2, description = ?3, schema_json = ?4, config_json = ?5 WHERE id = ?6",
        )
        .bind(if new_enabled { 1i64 } else { 0i64 })
        .bind(new_risk.as_str())
        .bind(&new_desc)
        .bind(&schema_str)
        .bind(&config_str)
        .bind(id)
        .execute(&mut *tx)
        .await?;

        audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor.to_string()),
                    action: "tool.updated".to_string(),
                    target_resource: format!("tool:{}", existing.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "tool_id": id,
                        "enabled": new_enabled,
                        "risk_tier": new_risk.as_str(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.get_by_id(id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("updated tool vanished".to_string()))
    }

    pub async fn list_all(&self, enabled_only: Option<bool>) -> Result<Vec<ToolDefinition>> {
        let enabled_filter = enabled_only.map(|b| if b { 1i64 } else { 0i64 });
        let rows = sqlx::query(
            r#"
            SELECT id, name, source_type, mcp_server_id, description, schema_json, risk_tier, config_json, enabled
            FROM tools
            WHERE (? IS NULL OR enabled = ?)
            ORDER BY name ASC
            "#,
        )
        .bind(enabled_filter)
        .bind(enabled_filter)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_tool_def).collect())
    }

    /// Tool Discovery (`D10`): returns only enabled tools permitted by `profile` (`AC-D10-001`).
    pub async fn discover_for_profile(
        &self,
        profile: Option<&PermissionProfileRecord>,
        query: Option<&str>,
    ) -> Result<Vec<ToolDefinition>> {
        self.discover_filtered(
            profile,
            &ToolDiscoveryFilter {
                query: query.map(|s| s.to_string()),
                ..Default::default()
            },
        )
        .await
    }

    /// Filtered discovery supporting keyword, category, source_type, and tag filters while enforcing `D9`.
    pub async fn discover_filtered(
        &self,
        profile: Option<&PermissionProfileRecord>,
        filter: &ToolDiscoveryFilter,
    ) -> Result<Vec<ToolDefinition>> {
        let all_enabled = self.list_all(Some(true)).await?;
        let permitted: Vec<ToolDefinition> = all_enabled
            .into_iter()
            .filter(|t| {
                self.permissions
                    .is_discoverable(profile, &t.name, t.risk_tier, t.is_read_only)
            })
            .collect();
        Ok(filter_tool_definitions(permitted, filter))
    }

    pub async fn schemas_for_profile(
        &self,
        profile: Option<&PermissionProfileRecord>,
    ) -> Result<Vec<ToolSpecForModel>> {
        let defs = self.discover_for_profile(profile, None).await?;
        Ok(defs
            .into_iter()
            .filter(|d| self.get_handler(&d.name).is_some())
            .map(|d| ToolSpecForModel {
                name: d.name,
                description: d.description,
                parameters_schema: d.schema_json,
            })
            .collect())
    }

    /// Validate call arguments against tool's registered JSON Schema (`M7`, `FR-A3-001`).
    pub fn validate_arguments(
        &self,
        tool: &ToolDefinition,
        arguments: &serde_json::Value,
    ) -> std::result::Result<(), Vec<String>> {
        let validator = jsonschema::validator_for(&tool.schema_json)
            .map_err(|e| vec![format!("invalid registered tool schema: {e}")])?;

        let errors: Vec<String> = validator
            .iter_errors(arguments)
            .map(|err| format!("{}: {}", err.instance_path, err))
            .collect();

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Apply keyword/category/source_type/tag filters to an already-authorized slice of tools (`D10`).
pub fn filter_tool_definitions(
    tools: Vec<ToolDefinition>,
    filter: &ToolDiscoveryFilter,
) -> Vec<ToolDefinition> {
    let q = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let cat = filter
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let src = filter
        .source_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let tag = filter
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    tools
        .into_iter()
        .filter(|t| {
            if let Some(ref want_cat) = cat
                && t.category.as_deref().map(str::to_lowercase).as_deref()
                    != Some(want_cat.as_str())
            {
                return false;
            }
            if let Some(ref want_src) = src
                && t.source_type.to_lowercase() != *want_src
            {
                return false;
            }
            if let Some(ref want_tag) = tag
                && !t.tags.iter().any(|tg| tg.to_lowercase() == *want_tag)
            {
                return false;
            }
            if let Some(ref needle) = q {
                let in_name = t.name.to_lowercase().contains(needle);
                let in_desc = t.description.to_lowercase().contains(needle);
                let in_cat = t
                    .category
                    .as_deref()
                    .map(|c| c.to_lowercase().contains(needle))
                    .unwrap_or(false);
                let in_tags = t.tags.iter().any(|tg| tg.to_lowercase().contains(needle));
                return in_name || in_desc || in_cat || in_tags;
            }
            true
        })
        .collect()
}

/// Built-in `discover_tools` handler (`D10`), strictly respecting caller agent's `D9` permission profile.
pub struct DiscoverToolsTool {
    pub registry: ToolRegistry,
}

#[derive(Deserialize)]
struct DiscoverToolsArgs {
    query: Option<String>,
    category: Option<String>,
    source_type: Option<String>,
    #[serde(default)]
    include_schema: bool,
}

#[async_trait]
impl ToolHandler for DiscoverToolsTool {
    fn name(&self) -> &str {
        "discover_tools"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: DiscoverToolsArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        // Resolve caller agent's permission profile & role allowed_tools fail-closed (`D9`, `I1`, `F-24`).
        let agent_meta: Option<(String, String)> = sqlx::query_as(
            "SELECT a.permission_profile_id, r.allowed_tools_json FROM agents a JOIN agent_roles r ON r.id = a.role_id WHERE a.id = ?1",
        )
        .bind(&ctx.agent_id)
        .fetch_optional(self.registry.db().read_pool())
        .await?;

        let (profile, role_allowed) = match agent_meta {
            Some((pid, allowed_json)) => {
                let prof = self.registry.permissions().load_profile(&pid).await?;
                let allowed: Vec<String> = serde_json::from_str(&allowed_json).unwrap_or_default();
                (prof, Some(allowed))
            }
            None => (None, None),
        };

        let tools = self
            .registry
            .discover_filtered(
                profile.as_ref(),
                &ToolDiscoveryFilter {
                    query: parsed.query,
                    category: parsed.category,
                    source_type: parsed.source_type,
                    tag: None,
                },
            )
            .await?;

        let items: Vec<serde_json::Value> = tools
            .into_iter()
            .filter(|t| self.registry.get_handler(&t.name).is_some())
            .filter(|t| match &role_allowed {
                Some(list) if !list.is_empty() && !list.iter().any(|x| x == "*") => {
                    list.iter().any(|x| x == &t.name)
                }
                _ => true,
            })
            .map(|t| {
                let mut obj = serde_json::json!({
                    "name": t.name,
                    "source_type": t.source_type,
                    "description": t.description,
                    "risk_tier": t.risk_tier.as_str(),
                    "is_read_only": t.is_read_only,
                    "category": t.category,
                    "tags": t.tags,
                });
                if parsed.include_schema {
                    obj["schema_json"] = t.schema_json;
                }
                obj
            })
            .collect();

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "count": items.len(),
                "tools": items,
            })
            .to_string(),
        ))
    }
}

fn validate_tool_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 128 {
        return Err(CraftoriaError::validation(
            "INVALID_TOOL_NAME",
            "tool name must be between 1 and 128 characters",
        ));
    }
    let valid = name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'));
    if !valid {
        return Err(CraftoriaError::validation(
            "INVALID_TOOL_NAME",
            "tool name contains invalid characters",
        ));
    }
    Ok(())
}

fn validate_tool_schema(name: &str, schema: &serde_json::Value) -> Result<()> {
    if !schema.is_object() {
        return Err(CraftoriaError::validation(
            "INVALID_TOOL_SCHEMA",
            format!("tool '{name}' schema_json must be a JSON object"),
        ));
    }
    jsonschema::validator_for(schema).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_TOOL_SCHEMA",
            format!("tool '{name}' has invalid JSON Schema: {e}"),
        )
    })?;
    Ok(())
}

fn row_to_tool_def(r: sqlx::sqlite::SqliteRow) -> ToolDefinition {
    let schema_str: String = r.get("schema_json");
    let config_str: String = r.get("config_json");
    let risk_str: String = r.get("risk_tier");

    let schema_json = serde_json::from_str(&schema_str).unwrap_or(serde_json::json!({}));
    let config_json: serde_json::Value =
        serde_json::from_str(&config_str).unwrap_or(serde_json::json!({}));

    let is_read_only = config_json
        .get("read_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let is_untrusted_output = config_json
        .get("untrusted_output")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let category = config_json
        .get("category")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let tags = config_json
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    ToolDefinition {
        id: r.get("id"),
        name: r.get("name"),
        source_type: r.get("source_type"),
        description: r.get("description"),
        schema_json,
        risk_tier: RiskTier::from_db(&risk_str).unwrap_or(RiskTier::High),
        is_read_only,
        is_untrusted_output,
        enabled: r.get::<i64, _>("enabled") == 1,
        category,
        tags,
        mcp_server_id: r.get("mcp_server_id"),
        config_json,
    }
}
