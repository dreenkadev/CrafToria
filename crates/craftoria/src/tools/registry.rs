use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::RiskTier;
use crate::security::permissions::{PermissionEvaluator, PermissionProfileRecord};
use crate::storage::Database;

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

#[async_trait]
pub trait ToolHandler: Send + Sync {
    fn name(&self) -> &str;
    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> Result<ToolHandlerOutput>;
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

    pub fn register_handler(&self, handler: Arc<dyn ToolHandler>) {
        let mut guard = self.handlers.write().expect("tool handler lock poisoned");
        guard.insert(handler.name().to_string(), handler);
    }

    pub fn get_handler(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        let guard = self.handlers.read().expect("tool handler lock poisoned");
        guard.get(name).cloned()
    }

    /// Persist a new tool definition after validating its JSON Schema (`M7`).
    pub async fn register_tool(
        &self,
        input: RegisterToolInput,
        handler: Option<Arc<dyn ToolHandler>>,
    ) -> Result<ToolDefinition> {
        if input.name.trim().is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_TOOL_NAME",
                "tool name cannot be empty",
            ));
        }

        // Validate schema is a valid JSON Schema (`M7`).
        jsonschema::validator_for(&input.schema_json).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_TOOL_SCHEMA",
                format!("tool '{}' has invalid JSON Schema: {e}", input.name),
            )
        })?;

        let id = format!("tl_{}", new_id());
        let now = now_utc_iso();
        let schema_str = serde_json::to_string(&input.schema_json).map_err(|e| {
            CraftoriaError::Internal(format!("serialize tool schema: {e}"))
        })?;
        let config_str = serde_json::json!({
            "read_only": input.is_read_only,
            "untrusted_output": input.is_untrusted_output,
        })
        .to_string();

        let mut tx = self.db.begin_write().await?;
        let res = sqlx::query(
            r#"
            INSERT INTO tools (
                id, name, source_type, description, schema_json, risk_tier, config_json, enabled, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.name)
        .bind(&input.source_type)
        .bind(&input.description)
        .bind(&schema_str)
        .bind(input.risk_tier.as_str())
        .bind(&config_str)
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "TOOL_NAME_CONFLICT",
                format!("tool '{}' already exists", input.name),
            ));
        }
        res?;
        tx.commit().await?;

        if let Some(h) = handler {
            self.register_handler(h);
        }

        Ok(ToolDefinition {
            id,
            name: input.name,
            source_type: input.source_type,
            description: input.description,
            schema_json: input.schema_json,
            risk_tier: input.risk_tier,
            is_read_only: input.is_read_only,
            is_untrusted_output: input.is_untrusted_output,
            enabled: true,
        })
    }

    pub async fn get_by_name(&self, name: &str) -> Result<Option<ToolDefinition>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, source_type, description, schema_json, risk_tier, config_json, enabled
            FROM tools
            WHERE name = ?
            "#,
        )
        .bind(name)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_tool_def))
    }

    pub async fn list_all(&self, enabled_only: Option<bool>) -> Result<Vec<ToolDefinition>> {
        let enabled_filter = enabled_only.map(|b| if b { 1i64 } else { 0i64 });
        let rows = sqlx::query(
            r#"
            SELECT id, name, source_type, description, schema_json, risk_tier, config_json, enabled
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
        let all_enabled = self.list_all(Some(true)).await?;
        let q = query.map(|s| s.to_lowercase());

        Ok(all_enabled
            .into_iter()
            .filter(|t| {
                self.permissions
                    .is_discoverable(profile, &t.name, t.risk_tier, t.is_read_only)
            })
            .filter(|t| match &q {
                None => true,
                Some(needle) => {
                    t.name.to_lowercase().contains(needle)
                        || t.description.to_lowercase().contains(needle)
                }
            })
            .collect())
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
    }
}
