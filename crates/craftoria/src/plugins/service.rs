use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use sqlx::Row;

use crate::core::config::PluginsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::observability::{
    ErrorCategory, ErrorSeverity, ErrorTracker, RecordErrorInput, RecoveryAction,
};
use crate::plugins::model::{
    ApprovePluginInput, InstallPluginInput, PluginApprovalStatus, PluginLifecycleState,
    PluginRecord, PluginValidateOutcome, UpdatePluginInput,
};
use crate::plugins::sandbox::{
    InProcessPluginEntrypoint, InProcessPluginRegistry, PluginToolHandler,
};
use crate::sdk::{PluginManifest, PluginRuntimeSpec, SandboxPolicy, validate_plugin_manifest};
use crate::security::approvals::ApprovalService;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::redaction::{SecretRedactor, SecretStore};
use crate::storage::Database;
use crate::tools::process::ProcessManager;
use crate::tools::registry::{BUILTIN_TOOL_NAMES, RegisterToolExtendedInput, ToolRegistry};
use crate::tools::ssrf::SsrfPolicy;

#[derive(Clone)]
pub struct PluginServiceDeps {
    pub db: Database,
    pub tools_registry: ToolRegistry,
    pub process_manager: ProcessManager,
    pub ssrf: SsrfPolicy,
    pub secrets: Arc<dyn SecretStore>,
    pub redactor: SecretRedactor,
    pub audit: AuditLogger,
    pub events: EventBus,
    pub errors: Option<ErrorTracker>,
    pub config: PluginsConfig,
    pub plugins_dir: PathBuf,
}

/// Manages `L1` plugin lifecycle (`install -> validate -> approve -> activate -> deactivate -> update -> remove`)
/// and crash isolation (`AC-L1-001`, `AC-L1-002`).
#[derive(Clone)]
pub struct PluginService {
    db: Database,
    tools_registry: ToolRegistry,
    process_manager: ProcessManager,
    ssrf: SsrfPolicy,
    secrets: Arc<dyn SecretStore>,
    redactor: SecretRedactor,
    audit: AuditLogger,
    events: EventBus,
    errors: Option<ErrorTracker>,
    config: PluginsConfig,
    plugins_dir: PathBuf,
    in_process: InProcessPluginRegistry,
}

impl PluginService {
    pub fn new(deps: PluginServiceDeps) -> Self {
        Self {
            db: deps.db,
            tools_registry: deps.tools_registry,
            process_manager: deps.process_manager,
            ssrf: deps.ssrf,
            secrets: deps.secrets,
            redactor: deps.redactor,
            audit: deps.audit,
            events: deps.events,
            errors: deps.errors,
            config: deps.config,
            plugins_dir: deps.plugins_dir,
            in_process: InProcessPluginRegistry::default(),
        }
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }

    /// Register an in-process Rust `L7` plugin handler for `sdk_in_process` plugins.
    pub async fn register_in_process_handler(
        &self,
        plugin_name: &str,
        entrypoint: &str,
        handler: Arc<dyn InProcessPluginEntrypoint>,
    ) {
        self.in_process
            .register(format!("{plugin_name}:{entrypoint}"), handler)
            .await;
    }

    /// Install a plugin in untrusted `installed` state (`enabled = false`, `approval_status = 'pending'`).
    /// Never auto-activates or auto-grants permissions (`FR-L1-002`, `AC-L1-001`).
    pub async fn install_plugin(
        &self,
        input: InstallPluginInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginRecord> {
        let name = input.manifest.name.trim().to_string();
        validate_plugin_slug(&name)?;

        // Reject collision with non-removed plugin of same name.
        if let Some(existing) = self.get_plugin_by_name(&name).await? {
            if existing.lifecycle_state != PluginLifecycleState::Removed {
                return Err(CraftoriaError::conflict(
                    "PLUGIN_ALREADY_INSTALLED",
                    format!(
                        "plugin '{}' already installed (state: {:?})",
                        name, existing.lifecycle_state
                    ),
                ));
            }
            // Purge tombstone row before clean reinstall.
            let mut tx = self.db.begin_write().await?;
            sqlx::query("DELETE FROM plugins WHERE id = ?")
                .bind(&existing.id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }

        tokio::fs::create_dir_all(&self.plugins_dir)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("create plugins root dir: {e}")))?;
        let canon_plugins_dir = std::fs::canonicalize(&self.plugins_dir)
            .map_err(|e| CraftoriaError::Internal(format!("canonicalize plugins dir: {e}")))?;
        let install_path = canon_plugins_dir.join(&name);
        if install_path.parent() != Some(canon_plugins_dir.as_path()) {
            return Err(CraftoriaError::forbidden(
                "PLUGIN_PATH_ESCAPE",
                "plugin install path escaped managed plugins directory",
            ));
        }
        tokio::fs::create_dir_all(&install_path)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("create plugin dir: {e}")))?;
        let canon_install_path = std::fs::canonicalize(&install_path)
            .map_err(|e| CraftoriaError::Internal(format!("canonicalize plugin dir: {e}")))?;
        if canon_install_path == canon_plugins_dir
            || !canon_install_path.starts_with(&canon_plugins_dir)
        {
            return Err(CraftoriaError::forbidden(
                "PLUGIN_PATH_ESCAPE",
                "plugin install directory resolved outside managed plugins root",
            ));
        }

        if let Some(src) = &input.source_dir
            && src.is_dir()
        {
            copy_dir_non_symlinks(src, &canon_install_path)?;
        }

        let manifest_str = serde_json::to_string_pretty(&input.manifest)
            .map_err(|e| CraftoriaError::Internal(format!("serialize manifest: {e}")))?;
        tokio::fs::write(canon_install_path.join("manifest.json"), &manifest_str)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("write manifest.json: {e}")))?;

        let id = format!("plg_{}", new_id());
        let now = now_utc_iso();
        // Initial sandbox policy is strictly deny-all until validated & approved.
        let initial_policy = SandboxPolicy {
            timeout_secs: self.config.default_timeout_secs,
            max_output_bytes: self.config.max_output_bytes,
            max_memory_bytes: self.config.max_memory_bytes,
            ..SandboxPolicy::default()
        };
        let policy_str = serde_json::to_string(&initial_policy)
            .map_err(|e| CraftoriaError::Internal(format!("serialize sandbox policy: {e}")))?;
        let manifest_json_str = serde_json::to_string(&input.manifest)
            .map_err(|e| CraftoriaError::Internal(format!("serialize manifest json: {e}")))?;
        let install_dir_str = canon_install_path.to_string_lossy().into_owned();

        let mut tx = self.db.begin_write().await?;
        let db_res: Result<()> = async {
            sqlx::query(
                r#"
                INSERT INTO plugins (
                    id, name, version, manifest_json, lifecycle_state, sandbox_policy_json,
                    enabled, installed_at, updated_at, approval_status, approved_permissions_json,
                    validation_errors_json, sdk_version, last_error, install_dir
                ) VALUES (?, ?, ?, ?, 'installed', ?, 0, ?, ?, 'pending', '[]', NULL, ?, NULL, ?)
                "#,
            )
            .bind(&id)
            .bind(&name)
            .bind(&input.manifest.version)
            .bind(&manifest_json_str)
            .bind(&policy_str)
            .bind(&now)
            .bind(&now)
            .bind(&input.manifest.sdk_version)
            .bind(&install_dir_str)
            .execute(&mut *tx)
            .await?;

            // When submitted from an agent task, also queue an `I3` approval record (`plugin_activation`).
            if let Some(task_id) = input.task_id.as_deref() {
                let apr_id = format!("apr_{}", new_id());
                let action_hash = ApprovalService::compute_action_hash(
                    "plugin_activation",
                    &name,
                    &serde_json::json!({
                        "plugin_id": id,
                        "version": input.manifest.version,
                        "permissions": input.manifest.permissions,
                    }),
                );
                let payload = serde_json::json!({
                    "plugin_id": id,
                    "plugin_name": name,
                    "version": input.manifest.version,
                    "permissions": input.manifest.permissions,
                    "action_hash": action_hash,
                });
                sqlx::query(
                    r#"
                    INSERT INTO approvals (
                        id, task_id, tool_execution_id, action_type, risk_tier, summary,
                        payload_redacted_json, status, created_at
                    ) VALUES (?, ?, NULL, 'plugin_activation', 'high', ?, ?, 'pending', ?)
                    "#,
                )
                .bind(&apr_id)
                .bind(task_id)
                .bind(format!("Approve plugin '{}' (v{}) permissions", name, input.manifest.version))
                .bind(payload.to_string())
                .bind(&now)
                .execute(&mut *tx)
                .await?;

                sqlx::query(
                    r#"
                    INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
                    VALUES (?, 'approval', 'warning', ?, ?, ?, ?)
                    "#,
                )
                .bind(format!("ntf_{}", new_id()))
                .bind(format!("Plugin approval required: {name}"))
                .bind(format!(
                    "Plugin '{name}' v{} requests permissions: {:?}",
                    input.manifest.version, input.manifest.permissions
                ))
                .bind(&apr_id)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            }

            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: "plugin.installed".to_string(),
                        target_resource: format!("plugin:{name}"),
                        outcome: "allow".to_string(),
                        metadata: serde_json::json!({
                            "plugin_id": id,
                            "version": input.manifest.version,
                            "sdk_version": input.manifest.sdk_version,
                            "permissions": input.manifest.permissions,
                            "enabled": false,
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;
            tx.commit().await?;
            Ok(())
        }
        .await;

        if let Err(e) = db_res {
            let _ = tokio::fs::remove_dir_all(&install_path).await;
            return Err(e);
        }

        self.events.publish(EventEnvelope::new(
            "plugin.installed",
            "plugin-svc",
            SourceDomain::Agent,
            id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "plugin_id": id,
                "name": name,
                "version": input.manifest.version,
                "lifecycle_state": "installed",
                "enabled": false,
            }),
        ));

        self.get_plugin(&id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("installed plugin missing".into()))
    }

    /// Validate a plugin manifest, SDK version compatibility, sandbox bounds, and tool schemas (`L1`, `L7`).
    pub async fn validate_plugin(
        &self,
        id_or_name: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginValidateOutcome> {
        let plugin = self.require_plugin(id_or_name).await?;
        if plugin.lifecycle_state == PluginLifecycleState::Removed {
            return Err(CraftoriaError::conflict(
                "PLUGIN_REMOVED",
                format!("plugin '{}' has been removed", plugin.name),
            ));
        }

        let mut report = validate_plugin_manifest(&plugin.manifest, BUILTIN_TOOL_NAMES);

        // Enforce runtime enablement policy from PluginsConfig & SSRF baseline.
        match &plugin.manifest.runtime {
            PluginRuntimeSpec::SubprocessRpc { .. } if !self.config.allow_subprocess_plugins => {
                report.valid = false;
                report.findings.push(crate::sdk::SdkValidationFinding {
                    severity: crate::sdk::SdkFindingSeverity::Error,
                    code: "SUBPROCESS_PLUGINS_DISABLED".to_string(),
                    message: "plugins.allow_subprocess_plugins is disabled in configuration"
                        .to_string(),
                });
            }
            PluginRuntimeSpec::Http { base_url, .. } => {
                if !self.config.allow_http_plugins {
                    report.valid = false;
                    report.findings.push(crate::sdk::SdkValidationFinding {
                        severity: crate::sdk::SdkFindingSeverity::Error,
                        code: "HTTP_PLUGINS_DISABLED".to_string(),
                        message: "plugins.allow_http_plugins is disabled in configuration"
                            .to_string(),
                    });
                } else if let Err(e) = self.ssrf.validate_and_resolve_url(base_url).await {
                    report.valid = false;
                    report.findings.push(crate::sdk::SdkValidationFinding {
                        severity: crate::sdk::SdkFindingSeverity::Error,
                        code: "PLUGIN_SSRF_BLOCKED".to_string(),
                        message: format!("plugin HTTP base_url rejected by SSRF guard: {e}"),
                    });
                }
            }
            _ => {}
        }

        // Preserve any tighter explicit sandbox bounds while deriving validated capabilities.
        let mut derived = report.derived_sandbox_policy.clone();
        derived.timeout_secs = derived
            .timeout_secs
            .min(self.config.default_timeout_secs.max(1));
        derived.max_output_bytes = derived
            .max_output_bytes
            .min(self.config.max_output_bytes.max(1024));
        derived.max_memory_bytes = self.config.max_memory_bytes;
        report.derived_sandbox_policy = derived.clone();

        let next_state = if report.valid {
            if plugin.lifecycle_state == PluginLifecycleState::Active {
                PluginLifecycleState::Active
            } else {
                PluginLifecycleState::Validated
            }
        } else {
            PluginLifecycleState::Failed
        };
        let next_enabled = next_state == PluginLifecycleState::Active;
        let errs_val = if report.findings.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&report.findings).unwrap_or_else(|_| "[]".to_string()))
        };
        let policy_str = serde_json::to_string(&derived)
            .map_err(|e| CraftoriaError::Internal(format!("serialize policy: {e}")))?;
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE plugins
            SET lifecycle_state = ?, sandbox_policy_json = ?, validation_errors_json = ?,
                enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(next_state.as_str())
        .bind(&policy_str)
        .bind(&errs_val)
        .bind(if next_enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: if report.valid {
                        "plugin.validated".to_string()
                    } else {
                        "plugin.validation_failed".to_string()
                    },
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: if report.valid { "allow" } else { "deny" }.to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "valid": report.valid,
                        "sdk_version_compatible": report.sdk_version_compatible,
                        "findings": report.findings,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        if !report.valid {
            self.unregister_plugin_tools_only(&plugin.id).await?;
        }

        let updated = self.require_plugin(&plugin.id).await?;
        Ok(PluginValidateOutcome {
            plugin: updated,
            report,
        })
    }

    /// Explicitly approve or reject plugin permissions (`FR-L1-002`, `I1`/`I3`).
    pub async fn approve_plugin(
        &self,
        id_or_name: &str,
        input: ApprovePluginInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginRecord> {
        let plugin = self.require_plugin(id_or_name).await?;
        if plugin.lifecycle_state == PluginLifecycleState::Removed {
            return Err(CraftoriaError::conflict(
                "PLUGIN_REMOVED",
                format!("plugin '{}' has been removed", plugin.name),
            ));
        }

        let now = now_utc_iso();
        let report = validate_plugin_manifest(&plugin.manifest, BUILTIN_TOOL_NAMES);
        if input.approved && !report.valid {
            return Err(CraftoriaError::validation(
                "PLUGIN_INVALID",
                "cannot approve a plugin whose manifest fails validation",
            ));
        }

        let next_approval = if input.approved {
            PluginApprovalStatus::Approved
        } else {
            PluginApprovalStatus::Rejected
        };

        let approved_perms = if input.approved {
            report.normalized_permissions
        } else {
            Vec::new()
        };
        let approved_perms_str = serde_json::to_string(&approved_perms)
            .map_err(|e| CraftoriaError::Internal(format!("serialize approved perms: {e}")))?;

        let mut next_policy = input
            .sandbox_policy
            .unwrap_or_else(|| report.derived_sandbox_policy.clone());
        next_policy.timeout_secs = next_policy
            .timeout_secs
            .min(self.config.default_timeout_secs.max(1));
        next_policy.max_output_bytes = next_policy
            .max_output_bytes
            .min(self.config.max_output_bytes.max(1024));
        if matches!(
            plugin.manifest.runtime,
            PluginRuntimeSpec::SubprocessRpc { .. }
        ) && input.approved
        {
            next_policy.allow_process = true;
        }
        let policy_str = serde_json::to_string(&next_policy)
            .map_err(|e| CraftoriaError::Internal(format!("serialize policy: {e}")))?;

        let next_enabled = if input.approved {
            plugin.enabled
        } else {
            false
        };
        let next_state =
            if !input.approved && plugin.lifecycle_state == PluginLifecycleState::Active {
                PluginLifecycleState::Disabled
            } else {
                plugin.lifecycle_state
            };

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE plugins
            SET approval_status = ?, approved_permissions_json = ?, sandbox_policy_json = ?,
                lifecycle_state = ?, enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(next_approval.as_str())
        .bind(&approved_perms_str)
        .bind(&policy_str)
        .bind(next_state.as_str())
        .bind(if next_enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: if input.approved {
                        "plugin.approved".to_string()
                    } else {
                        "plugin.rejected".to_string()
                    },
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: if input.approved { "approve" } else { "deny" }.to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "approved_permissions": approved_perms,
                        "note": input.note,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        if !input.approved {
            self.unregister_plugin_tools_only(&plugin.id).await?;
        }

        self.require_plugin(&plugin.id).await
    }

    /// Activate a validated & approved plugin (`FR-L1-001`, `FR-L1-002`, `AC-L1-001`).
    pub async fn activate_plugin(
        &self,
        id_or_name: &str,
        confirm_permissions: bool,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginRecord> {
        let mut plugin = self.require_plugin(id_or_name).await?;

        match plugin.lifecycle_state {
            PluginLifecycleState::Removed => {
                return Err(CraftoriaError::conflict(
                    "PLUGIN_REMOVED",
                    format!("plugin '{}' has been removed", plugin.name),
                ));
            }
            PluginLifecycleState::Installed => {
                return Err(CraftoriaError::validation(
                    "PLUGIN_NOT_VALIDATED",
                    format!(
                        "plugin '{}' must be validated before activation (`validate_plugin`)",
                        plugin.name
                    ),
                ));
            }
            PluginLifecycleState::Failed => {
                return Err(CraftoriaError::validation(
                    "PLUGIN_FAILED",
                    format!(
                        "plugin '{}' is in failed state; re-validate before re-activating",
                        plugin.name
                    ),
                ));
            }
            PluginLifecycleState::Validated
            | PluginLifecycleState::Disabled
            | PluginLifecycleState::Active => {}
        }

        let report = validate_plugin_manifest(&plugin.manifest, BUILTIN_TOOL_NAMES);
        if !report.valid {
            return Err(CraftoriaError::validation(
                "PLUGIN_NOT_VALIDATED",
                format!("plugin '{}' manifest validation failed", plugin.name),
            ));
        }

        if plugin.approval_status == PluginApprovalStatus::Rejected {
            return Err(CraftoriaError::forbidden(
                "PLUGIN_APPROVAL_REJECTED",
                format!("plugin '{}' permission approval was rejected", plugin.name),
            ));
        }

        if plugin.approval_status != PluginApprovalStatus::Approved {
            if !confirm_permissions {
                return Err(CraftoriaError::forbidden(
                    "PLUGIN_APPROVAL_REQUIRED",
                    format!(
                        "plugin '{}' requires explicit permission approval before activation (permissions: {:?})",
                        plugin.name, report.normalized_permissions
                    ),
                ));
            }
            plugin = self
                .approve_plugin(
                    &plugin.id,
                    ApprovePluginInput {
                        approved: true,
                        sandbox_policy: None,
                        note: Some("confirmed on activate".to_string()),
                    },
                    actor_id,
                    correlation_id,
                )
                .await?;
        }

        // Enforce that no unapproved permissions were introduced since approval.
        let approved_set: BTreeSet<&String> = plugin.approved_permissions.iter().collect();
        for perm in &report.normalized_permissions {
            if !approved_set.contains(perm) {
                return Err(CraftoriaError::forbidden(
                    "PLUGIN_PERMISSIONS_NOT_APPROVED",
                    format!(
                        "plugin '{}' requests unapproved permission '{perm}'",
                        plugin.name
                    ),
                ));
            }
        }

        // Register plugin tools in SQLite + runtime ToolRegistry without built-in shadowing.
        self.register_plugin_tools(&plugin).await?;

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE plugins
            SET lifecycle_state = 'active', enabled = 1, last_error = NULL, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "plugin.activated".to_string(),
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "version": plugin.version,
                        "tools": plugin.manifest.tools.iter().map(|t| format!("plugin.{}.{}", plugin.name, t.name)).collect::<Vec<_>>(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.events.publish(EventEnvelope::new(
            "plugin.activated",
            "plugin-svc",
            SourceDomain::Agent,
            plugin.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "plugin_id": plugin.id,
                "name": plugin.name,
                "lifecycle_state": "active",
            }),
        ));

        self.require_plugin(&plugin.id).await
    }

    /// Cleanly deactivate an active plugin and unregister its `D1` tools (`FR-L1-001`).
    pub async fn deactivate_plugin(
        &self,
        id_or_name: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginRecord> {
        let plugin = self.require_plugin(id_or_name).await?;
        if plugin.lifecycle_state == PluginLifecycleState::Removed {
            return Err(CraftoriaError::conflict(
                "PLUGIN_REMOVED",
                format!("plugin '{}' has been removed", plugin.name),
            ));
        }

        self.unregister_plugin_tools_only(&plugin.id).await?;

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE plugins SET lifecycle_state = 'disabled', enabled = 0, updated_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "plugin.deactivated".to_string(),
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "plugin_id": plugin.id }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.events.publish(EventEnvelope::new(
            "plugin.deactivated",
            "plugin-svc",
            SourceDomain::Agent,
            plugin.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "plugin_id": plugin.id,
                "name": plugin.name,
                "lifecycle_state": "disabled",
            }),
        ));

        self.require_plugin(&plugin.id).await
    }

    /// Update a plugin manifest or sandbox policy (`SECURITY-ARCHITECTURE §18`):
    /// resets lifecycle to `validated` (`enabled = false`), and resets `approval_status = 'pending'`
    /// if permissions escalated!
    pub async fn update_plugin(
        &self,
        id_or_name: &str,
        input: UpdatePluginInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PluginRecord> {
        let plugin = self.require_plugin(id_or_name).await?;
        if plugin.lifecycle_state == PluginLifecycleState::Removed {
            return Err(CraftoriaError::conflict(
                "PLUGIN_REMOVED",
                format!("plugin '{}' has been removed", plugin.name),
            ));
        }

        let new_manifest = input.manifest.unwrap_or_else(|| plugin.manifest.clone());
        if new_manifest.name != plugin.name {
            return Err(CraftoriaError::validation(
                "PLUGIN_NAME_IMMUTABLE",
                "plugin update cannot change plugin name",
            ));
        }

        let mut report = validate_plugin_manifest(&new_manifest, BUILTIN_TOOL_NAMES);
        match &new_manifest.runtime {
            PluginRuntimeSpec::SubprocessRpc { .. } if !self.config.allow_subprocess_plugins => {
                report.valid = false;
                report.findings.push(crate::sdk::SdkValidationFinding {
                    severity: crate::sdk::SdkFindingSeverity::Error,
                    code: "SUBPROCESS_PLUGINS_DISABLED".to_string(),
                    message: "plugins.allow_subprocess_plugins is disabled in configuration"
                        .to_string(),
                });
            }
            PluginRuntimeSpec::Http { base_url, .. } => {
                if !self.config.allow_http_plugins {
                    report.valid = false;
                    report.findings.push(crate::sdk::SdkValidationFinding {
                        severity: crate::sdk::SdkFindingSeverity::Error,
                        code: "HTTP_PLUGINS_DISABLED".to_string(),
                        message: "plugins.allow_http_plugins is disabled in configuration"
                            .to_string(),
                    });
                } else if let Err(e) = self.ssrf.validate_and_resolve_url(base_url).await {
                    report.valid = false;
                    report.findings.push(crate::sdk::SdkValidationFinding {
                        severity: crate::sdk::SdkFindingSeverity::Error,
                        code: "PLUGIN_SSRF_BLOCKED".to_string(),
                        message: format!("plugin HTTP base_url rejected by SSRF guard: {e}"),
                    });
                }
            }
            _ => {}
        }
        if !report.valid {
            return Err(CraftoriaError::validation(
                "INVALID_PLUGIN_MANIFEST",
                format!("updated plugin manifest invalid: {:?}", report.findings),
            ));
        }

        let old_approved: BTreeSet<String> = plugin.approved_permissions.iter().cloned().collect();
        let perms_increased = report
            .normalized_permissions
            .iter()
            .any(|p| !old_approved.contains(p));
        let runtime_changed = serde_json::to_value(&new_manifest.runtime).ok()
            != serde_json::to_value(&plugin.manifest.runtime).ok();
        let policy_widened = input
            .sandbox_policy
            .as_ref()
            .is_some_and(|pol| sandbox_policy_widens(&plugin.sandbox_policy, pol));

        let requires_reapproval = perms_increased || runtime_changed || policy_widened;
        let next_approval = if requires_reapproval {
            PluginApprovalStatus::Pending
        } else {
            plugin.approval_status
        };
        let next_approved_perms = if requires_reapproval {
            Vec::new()
        } else {
            plugin.approved_permissions.clone()
        };

        let mut next_policy = if requires_reapproval {
            report.derived_sandbox_policy.clone()
        } else {
            input
                .sandbox_policy
                .unwrap_or_else(|| report.derived_sandbox_policy.clone())
        };
        next_policy.timeout_secs = next_policy
            .timeout_secs
            .min(self.config.default_timeout_secs.max(1));
        next_policy.max_output_bytes = next_policy
            .max_output_bytes
            .min(self.config.max_output_bytes.max(1024));

        self.unregister_plugin_tools_only(&plugin.id).await?;

        if let Some(dir) = &plugin.install_dir {
            let p = Path::new(dir);
            if p.is_dir() {
                let _ = tokio::fs::write(
                    p.join("manifest.json"),
                    serde_json::to_string_pretty(&new_manifest).unwrap_or_default(),
                )
                .await;
            }
        }

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            UPDATE plugins
            SET version = ?, sdk_version = ?, manifest_json = ?, lifecycle_state = 'validated',
                sandbox_policy_json = ?, approval_status = ?, approved_permissions_json = ?,
                validation_errors_json = NULL, enabled = 0, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&new_manifest.version)
        .bind(&new_manifest.sdk_version)
        .bind(serde_json::to_string(&new_manifest).unwrap_or_else(|_| "{}".into()))
        .bind(serde_json::to_string(&next_policy).unwrap_or_else(|_| "{}".into()))
        .bind(next_approval.as_str())
        .bind(serde_json::to_string(&next_approved_perms).unwrap_or_else(|_| "[]".into()))
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "plugin.updated".to_string(),
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "new_version": new_manifest.version,
                        "permissions_escalated": perms_increased,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.require_plugin(&plugin.id).await
    }

    /// Remove a plugin (`lifecycle_state = 'removed'`, delete tools & disk dir; optionally purge DB row).
    pub async fn remove_plugin(
        &self,
        id_or_name: &str,
        purge: bool,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let plugin = self.require_plugin(id_or_name).await?;
        self.unregister_plugin_tools_only(&plugin.id).await?;

        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM tools WHERE plugin_id = ?")
            .bind(&plugin.id)
            .execute(&mut *tx)
            .await?;

        if purge {
            sqlx::query("DELETE FROM plugins WHERE id = ?")
                .bind(&plugin.id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE plugins SET lifecycle_state = 'removed', enabled = 0, updated_at = ? WHERE id = ?",
            )
            .bind(&now)
            .bind(&plugin.id)
            .execute(&mut *tx)
            .await?;
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "plugin.removed".to_string(),
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "purged": purge,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        if let Some(dir) = &plugin.install_dir
            && let Ok(canon_root) = std::fs::canonicalize(&self.plugins_dir)
            && let Ok(canon_dir) = std::fs::canonicalize(dir)
            && canon_dir != canon_root
            && canon_dir.starts_with(&canon_root)
        {
            let _ = tokio::fs::remove_dir_all(&canon_dir).await;
        }

        self.events.publish(EventEnvelope::new(
            "plugin.removed",
            "plugin-svc",
            SourceDomain::Agent,
            plugin.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "plugin_id": plugin.id,
                "name": plugin.name,
            }),
        ));

        Ok(())
    }

    /// Isolate and disable a crashed/faulting plugin without affecting core Craftoria runtime (`AC-L1-002`).
    pub async fn isolate_crashed_plugin(
        &self,
        plugin_id: &str,
        reason: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let Some(plugin) = self.get_plugin(plugin_id).await? else {
            return Ok(());
        };
        self.unregister_plugin_tools_only(&plugin.id).await?;

        let scrubbed = self.redactor.redact_str(reason);
        let now = now_utc_iso();
        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE plugins SET lifecycle_state = 'failed', enabled = 0, last_error = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&scrubbed)
        .bind(&now)
        .bind(&plugin.id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
            VALUES (?, 'system', 'error', ?, ?, ?, ?)
            "#,
        )
        .bind(format!("ntf_{}", new_id()))
        .bind(format!("Plugin '{}' isolated after crash", plugin.name))
        .bind(&scrubbed)
        .bind(&plugin.id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "system".to_string(),
                    actor_id: Some("plugin_sandbox".to_string()),
                    action: "plugin.crashed_isolated".to_string(),
                    target_resource: format!("plugin:{}", plugin.name),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "plugin_id": plugin.id,
                        "reason": scrubbed,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        if let Some(tracker) = &self.errors {
            tracker
                .record(RecordErrorInput {
                    category: ErrorCategory::Tool,
                    subcategory: "plugin_crash".to_string(),
                    error_code: "PLUGIN_CRASH_ISOLATED".to_string(),
                    severity: ErrorSeverity::Error,
                    message: scrubbed.clone(),
                    recovery_action: RecoveryAction::Degraded,
                    task_id: None,
                    agent_id: None,
                    session_id: None,
                    provider_id: None,
                    model_id: None,
                    tool_name: Some(format!("plugin:{}", plugin.name)),
                    correlation_id: Some(correlation_id.to_string()),
                    causation_id: None,
                    context_json: serde_json::json!({ "plugin_id": plugin.id }),
                })
                .await;
        }

        self.events.publish(EventEnvelope::new(
            "plugin.failed",
            "plugin-sandbox",
            SourceDomain::Security,
            plugin.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "plugin_id": plugin.id,
                "name": plugin.name,
                "error": scrubbed,
            }),
        ));

        Ok(())
    }

    /// Startup reload hook: re-register active, approved plugins cleanly on boot.
    pub async fn reload_active_plugins(&self) -> Result<usize> {
        let plugins = self.list_plugins(Some("active")).await?;
        let mut count = 0usize;
        for pl in plugins {
            if pl.enabled && pl.approval_status == PluginApprovalStatus::Approved {
                let report = validate_plugin_manifest(&pl.manifest, BUILTIN_TOOL_NAMES);
                if report.valid {
                    if self.register_plugin_tools(&pl).await.is_ok() {
                        count += 1;
                    } else {
                        let _ = self
                            .isolate_crashed_plugin(
                                &pl.id,
                                "failed tool registration during startup reload",
                                "startup",
                            )
                            .await;
                    }
                } else {
                    let _ = self
                        .isolate_crashed_plugin(
                            &pl.id,
                            "manifest validation failed during startup reload",
                            "startup",
                        )
                        .await;
                }
            }
        }
        Ok(count)
    }

    pub async fn list_plugins(&self, state_filter: Option<&str>) -> Result<Vec<PluginRecord>> {
        let rows = if let Some(st) = state_filter {
            sqlx::query(
                r#"
                SELECT id, name, version, manifest_json, lifecycle_state, sandbox_policy_json,
                       enabled, installed_at, updated_at, approval_status, approved_permissions_json,
                       validation_errors_json, sdk_version, last_error, install_dir
                FROM plugins
                WHERE lifecycle_state = ?
                ORDER BY installed_at ASC
                "#,
            )
            .bind(st)
            .fetch_all(self.db.read_pool())
            .await?
        } else {
            sqlx::query(
                r#"
                SELECT id, name, version, manifest_json, lifecycle_state, sandbox_policy_json,
                       enabled, installed_at, updated_at, approval_status, approved_permissions_json,
                       validation_errors_json, sdk_version, last_error, install_dir
                FROM plugins
                WHERE lifecycle_state != 'removed'
                ORDER BY installed_at ASC
                "#,
            )
            .fetch_all(self.db.read_pool())
            .await?
        };
        Ok(rows.into_iter().filter_map(row_to_plugin).collect())
    }

    pub async fn get_plugin(&self, id: &str) -> Result<Option<PluginRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, version, manifest_json, lifecycle_state, sandbox_policy_json,
                   enabled, installed_at, updated_at, approval_status, approved_permissions_json,
                   validation_errors_json, sdk_version, last_error, install_dir
            FROM plugins
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.and_then(row_to_plugin))
    }

    pub async fn get_plugin_by_name(&self, name: &str) -> Result<Option<PluginRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, version, manifest_json, lifecycle_state, sandbox_policy_json,
                   enabled, installed_at, updated_at, approval_status, approved_permissions_json,
                   validation_errors_json, sdk_version, last_error, install_dir
            FROM plugins
            WHERE name = ?
            "#,
        )
        .bind(name)
        .fetch_optional(self.db.read_pool())
        .await?;
        Ok(row.and_then(row_to_plugin))
    }

    async fn require_plugin(&self, id_or_name: &str) -> Result<PluginRecord> {
        if let Some(p) = self.get_plugin(id_or_name).await? {
            return Ok(p);
        }
        if let Some(p) = self.get_plugin_by_name(id_or_name).await? {
            return Ok(p);
        }
        Err(CraftoriaError::not_found(
            "PLUGIN_NOT_FOUND",
            format!("plugin '{id_or_name}' not found"),
        ))
    }

    async fn register_plugin_tools(&self, plugin: &PluginRecord) -> Result<()> {
        for decl in &plugin.manifest.tools {
            let namespaced = format!("plugin.{}.{}", plugin.name, decl.name);
            let untrusted = decl.untrusted_output.unwrap_or(true);
            let default_risk = if decl.read_only {
                RiskTier::Low
            } else {
                RiskTier::High
            };
            let risk = decl.risk_tier.unwrap_or(default_risk);
            let cfg_json = serde_json::json!({
                "read_only": decl.read_only,
                "untrusted_output": untrusted,
                "category": decl.category.clone().unwrap_or_else(|| "plugin".to_string()),
                "tags": decl.tags,
                "plugin_name": plugin.name,
                "local_tool_name": decl.name,
            });

            let handler = Arc::new(PluginToolHandler {
                registered_name: namespaced.clone(),
                plugin_id: plugin.id.clone(),
                plugin_name: plugin.name.clone(),
                local_tool_name: decl.name.clone(),
                tool_path: decl.path.clone(),
                untrusted_output: untrusted,
                timeout_override: decl.timeout_secs,
                service: self.clone(),
                process_manager: self.process_manager.clone(),
                ssrf: self.ssrf.clone(),
                secrets: self.secrets.clone(),
                redactor: self.redactor.clone(),
                config: self.config.clone(),
                in_process: self.in_process.clone(),
            });

            if let Some(existing) = self.tools_registry.get_by_name(&namespaced).await? {
                if existing.source_type != "plugin" {
                    return Err(CraftoriaError::forbidden(
                        "PLUGIN_TOOL_CONFLICT",
                        format!("tool '{namespaced}' collides with existing non-plugin tool"),
                    ));
                }
                let mut tx = self.db.begin_write().await?;
                sqlx::query(
                    "UPDATE tools SET description = ?, schema_json = ?, risk_tier = ?, config_json = ?, enabled = 1 WHERE id = ?",
                )
                .bind(&decl.description)
                .bind(serde_json::to_string(&decl.parameters_schema).unwrap_or_default())
                .bind(risk.as_str())
                .bind(serde_json::to_string(&cfg_json).unwrap_or_default())
                .bind(&existing.id)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                self.tools_registry
                    .register_external_handler("plugin", handler)?;
            } else {
                self.tools_registry
                    .register_tool_extended(
                        RegisterToolExtendedInput {
                            name: namespaced.clone(),
                            source_type: "plugin".to_string(),
                            description: decl.description.clone(),
                            schema_json: decl.parameters_schema.clone(),
                            risk_tier: risk,
                            config_json: cfg_json,
                            mcp_server_id: None,
                            plugin_id: Some(plugin.id.clone()),
                            enabled: true,
                        },
                        Some(handler),
                    )
                    .await?;
            }
        }
        Ok(())
    }

    async fn unregister_plugin_tools_only(&self, plugin_id: &str) -> Result<()> {
        let rows = sqlx::query("SELECT name FROM tools WHERE plugin_id = ?")
            .bind(plugin_id)
            .fetch_all(self.db.read_pool())
            .await?;
        for r in rows {
            let tname: String = r.get("name");
            self.tools_registry.unregister_handler(&tname);
        }
        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE tools SET enabled = 0 WHERE plugin_id = ?")
            .bind(plugin_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn row_to_plugin(r: sqlx::sqlite::SqliteRow) -> Option<PluginRecord> {
    let manifest_str: String = r.get("manifest_json");
    let manifest: PluginManifest = serde_json::from_str(&manifest_str).ok()?;
    let state_str: String = r.get("lifecycle_state");
    let lifecycle_state =
        PluginLifecycleState::from_db(&state_str).unwrap_or(PluginLifecycleState::Failed);
    let apr_str: String = r
        .try_get::<String, _>("approval_status")
        .unwrap_or_else(|_| "pending".to_string());
    let approval_status =
        PluginApprovalStatus::from_db(&apr_str).unwrap_or(PluginApprovalStatus::Pending);
    let approved_str: String = r
        .try_get::<String, _>("approved_permissions_json")
        .unwrap_or_else(|_| "[]".to_string());
    let approved_permissions: Vec<String> = serde_json::from_str(&approved_str).unwrap_or_default();
    let policy_str: String = r.get("sandbox_policy_json");
    let sandbox_policy: SandboxPolicy = serde_json::from_str(&policy_str).unwrap_or_default();
    let val_errs: Option<String> = r.try_get("validation_errors_json").ok().flatten();
    let validation_errors = val_errs.and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let sdk_version: String = r
        .try_get::<String, _>("sdk_version")
        .unwrap_or_else(|_| "1.0".to_string());

    Some(PluginRecord {
        id: r.get("id"),
        name: r.get("name"),
        version: r.get("version"),
        sdk_version,
        manifest,
        lifecycle_state,
        approval_status,
        approved_permissions,
        sandbox_policy,
        validation_errors,
        last_error: r.try_get("last_error").ok().flatten(),
        install_dir: r.try_get("install_dir").ok().flatten(),
        enabled: r.get::<i64, _>("enabled") == 1,
        installed_at: r.get("installed_at"),
        updated_at: r.get("updated_at"),
    })
}

fn copy_dir_non_symlinks(src: &Path, dst: &Path) -> Result<()> {
    for entry in std::fs::read_dir(src)
        .map_err(|e| CraftoriaError::Internal(format!("read plugin source dir: {e}")))?
    {
        let entry = entry.map_err(|e| CraftoriaError::Internal(format!("read dir entry: {e}")))?;
        let ft = entry
            .file_type()
            .map_err(|e| CraftoriaError::Internal(format!("stat dir entry: {e}")))?;
        if ft.is_symlink() {
            return Err(CraftoriaError::validation(
                "PLUGIN_SYMLINK_FORBIDDEN",
                "symlinks inside plugin package are rejected for security (I6)",
            ));
        }
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if ft.is_dir() {
            std::fs::create_dir_all(&dst_path)
                .map_err(|e| CraftoriaError::Internal(format!("create subdir: {e}")))?;
            copy_dir_non_symlinks(&src_path, &dst_path)?;
        } else if ft.is_file() {
            std::fs::copy(&src_path, &dst_path)
                .map_err(|e| CraftoriaError::Internal(format!("copy plugin file: {e}")))?;
        }
    }
    Ok(())
}

fn validate_plugin_slug(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 64 {
        return Err(CraftoriaError::validation(
            "INVALID_PLUGIN_NAME",
            "plugin name must be 1..=64 ASCII characters",
        ));
    }
    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err(CraftoriaError::validation(
            "INVALID_PLUGIN_NAME",
            "plugin name must start with a lowercase letter or digit",
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return Err(CraftoriaError::validation(
            "INVALID_PLUGIN_NAME",
            "plugin name may only contain lowercase letters, digits, '-' and '_'",
        ));
    }
    Ok(())
}

fn sandbox_policy_widens(old: &SandboxPolicy, new: &SandboxPolicy) -> bool {
    if (!old.allow_fs_read && new.allow_fs_read)
        || (!old.allow_fs_write && new.allow_fs_write)
        || (!old.allow_network && new.allow_network)
        || (!old.allow_process && new.allow_process)
        || (old.workspace_only && !new.workspace_only)
        || new.timeout_secs > old.timeout_secs
        || new.max_output_bytes > old.max_output_bytes
    {
        return true;
    }
    let old_secrets: BTreeSet<&String> = old.approved_secret_refs.iter().collect();
    new.approved_secret_refs
        .iter()
        .any(|s| !old_secrets.contains(s))
}
