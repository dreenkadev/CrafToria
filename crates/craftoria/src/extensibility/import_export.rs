use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::agent::domain::{AgentRepository, CreateAgentInput, CreateRoleInput};
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::settings::{ConfigStore, validate_setting_key_value};
use crate::core::types::DefaultRiskPolicy;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::{PermissionRules, validate_permission_rules};
use crate::security::redaction::SecretRedactor;
use crate::skills::model::{
    InstallSkillInput, SkillDiscoveryQuery, SkillSourceType, UpdateSkillInput,
};
use crate::skills::service::SkillService;
use crate::storage::Database;

pub const CURRENT_BUNDLE_KIND: &str = "craftoria.portable_bundle";
pub const CURRENT_BUNDLE_VERSION: &str = "1.0";

const ELEVATED_TOOLS: &[&str] = &[
    "*",
    "terminal",
    "process_spawn",
    "write_file",
    "edit_file",
    "patch_file",
    "delete_file",
    "git_commit",
    "git_push",
    "git_reset",
    "plugin_exec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    #[default]
    Skip,
    Rename,
    Overwrite,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExportBundleInput {
    #[serde(default)]
    pub resources: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportBundleInput {
    pub bundle: PortableBundle,
    #[serde(default)]
    pub conflict_policy: ConflictPolicy,
    #[serde(default)]
    pub confirm_permissions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedPermissionProfile {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub rules: PermissionRules,
    pub default_risk_policy: String,
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedAgentRole {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub system_prompt: String,
    pub default_model_id: Option<String>,
    pub default_profile_id: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedAgent {
    pub id: String,
    pub name: String,
    pub role_id: String,
    pub permission_profile_id: String,
    pub preferred_model_id: Option<String>,
    pub config_json: Value,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedSkill {
    pub name: String,
    pub version: String,
    pub description: String,
    pub source_type: SkillSourceType,
    pub content_markdown: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedWorkflow {
    pub id: String,
    pub name: String,
    pub version: i64,
    pub description: Option<String>,
    pub definition_json: Value,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedSetting {
    pub key: String,
    pub value: Value,
}

/// Portable versioned configuration/entity bundle (`L6`, `FR-L6-001`, `FR-L6-002`).
/// Strictly excludes all `I4` secrets and credentials.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableBundle {
    pub bundle_kind: String,
    pub bundle_version: String,
    pub craftoria_version: String,
    pub exported_at: String,
    #[serde(default)]
    pub checksum_sha256: String,
    #[serde(default)]
    pub permission_profiles: Vec<ExportedPermissionProfile>,
    #[serde(default)]
    pub agent_roles: Vec<ExportedAgentRole>,
    #[serde(default)]
    pub agents: Vec<ExportedAgent>,
    #[serde(default)]
    pub skills: Vec<ExportedSkill>,
    #[serde(default)]
    pub workflows: Vec<ExportedWorkflow>,
    #[serde(default)]
    pub settings: Vec<ExportedSetting>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportBundleReport {
    pub imported_profiles: usize,
    pub imported_roles: usize,
    pub imported_agents: usize,
    pub imported_skills: usize,
    pub imported_workflows: usize,
    pub imported_settings: usize,
    pub skipped: Vec<String>,
    pub renamed: Vec<String>,
    pub overwritten: Vec<String>,
    pub skills_pending_approval: Vec<String>,
}

/// Manages portable `L6` Import & Export across profiles, roles, agents, skills, workflows,
/// and non-secret `L5` runtime settings.
#[derive(Clone)]
pub struct ImportExportService {
    db: Database,
    agents: AgentRepository,
    skills: SkillService,
    config_store: ConfigStore,
    audit: AuditLogger,
    redactor: SecretRedactor,
}

impl ImportExportService {
    pub fn new(
        db: Database,
        agents: AgentRepository,
        skills: SkillService,
        config_store: ConfigStore,
        audit: AuditLogger,
        redactor: SecretRedactor,
    ) -> Self {
        Self {
            db,
            agents,
            skills,
            config_store,
            audit,
            redactor,
        }
    }

    /// Export selected entities into a versioned, checksum-tagged, secret-free `PortableBundle` (`FR-L6-001`).
    pub async fn export_bundle(
        &self,
        input: ExportBundleInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<PortableBundle> {
        let wants_all = input.resources.is_empty()
            || input
                .resources
                .iter()
                .any(|r| r.eq_ignore_ascii_case("all"));
        let wants =
            |k: &str| wants_all || input.resources.iter().any(|r| r.eq_ignore_ascii_case(k));

        let mut bundle = PortableBundle {
            bundle_kind: CURRENT_BUNDLE_KIND.to_string(),
            bundle_version: CURRENT_BUNDLE_VERSION.to_string(),
            craftoria_version: env!("CARGO_PKG_VERSION").to_string(),
            exported_at: now_utc_iso(),
            checksum_sha256: String::new(),
            permission_profiles: Vec::new(),
            agent_roles: Vec::new(),
            agents: Vec::new(),
            skills: Vec::new(),
            workflows: Vec::new(),
            settings: Vec::new(),
        };

        if wants("permission_profiles") || wants("profiles") {
            let rows = sqlx::query(
                "SELECT id, name, description, rules_json, default_risk_policy, is_builtin FROM permission_profiles ORDER BY id ASC",
            )
            .fetch_all(self.db.read_pool())
            .await?;
            for r in rows {
                let rules: PermissionRules = serde_json::from_str(
                    &r.get::<String, _>("rules_json"),
                )
                .unwrap_or(PermissionRules {
                    allow: Vec::new(),
                    deny: Vec::new(),
                });
                bundle.permission_profiles.push(ExportedPermissionProfile {
                    id: r.get("id"),
                    name: r.get("name"),
                    description: r.get("description"),
                    rules,
                    default_risk_policy: r.get("default_risk_policy"),
                    is_builtin: r.get::<i64, _>("is_builtin") == 1,
                });
            }
        }

        if wants("agent_roles") || wants("roles") {
            for r in self.agents.list_roles().await? {
                bundle.agent_roles.push(ExportedAgentRole {
                    id: r.id,
                    name: r.name,
                    description: r.description,
                    system_prompt: self.redactor.redact_str(&r.system_prompt),
                    default_model_id: r.default_model_id,
                    default_profile_id: r.default_profile_id,
                    allowed_tools: r.allowed_tools,
                    is_builtin: r.is_builtin,
                });
            }
        }

        if wants("agents") {
            for a in self.agents.list_agents(None).await? {
                bundle.agents.push(ExportedAgent {
                    id: a.id,
                    name: a.name,
                    role_id: a.role_id,
                    permission_profile_id: a.permission_profile_id,
                    preferred_model_id: a.preferred_model_id,
                    config_json: strip_secret_fields(&self.redactor.redact_json(&a.config_json)),
                    enabled: a.enabled,
                });
            }
        }

        if wants("skills") {
            let hits = self
                .skills
                .list_and_search(SkillDiscoveryQuery {
                    limit: 200,
                    ..Default::default()
                })
                .await?;
            for hit in hits {
                if hit.skill.source_type == SkillSourceType::Builtin {
                    continue;
                }
                if let Ok(details) = self.skills.get_skill_details(&hit.skill.id).await
                    && let Some(md) = details.content_markdown
                {
                    bundle.skills.push(ExportedSkill {
                        name: hit.skill.name,
                        version: hit.skill.version,
                        description: hit.skill.description,
                        source_type: hit.skill.source_type,
                        content_markdown: self.redactor.redact_str(&md),
                    });
                }
            }
        }

        if wants("workflows") {
            let rows = sqlx::query(
                "SELECT id, name, version, description, definition_json, enabled FROM workflows ORDER BY created_at ASC",
            )
            .fetch_all(self.db.read_pool())
            .await?;
            for r in rows {
                let raw_def: String = r.get("definition_json");
                let def_val = serde_json::from_str::<Value>(&raw_def).unwrap_or_default();
                bundle.workflows.push(ExportedWorkflow {
                    id: r.get("id"),
                    name: r.get("name"),
                    version: r.get("version"),
                    description: r.get("description"),
                    definition_json: strip_secret_fields(&self.redactor.redact_json(&def_val)),
                    enabled: r.get::<i64, _>("enabled") == 1,
                });
            }
        }

        if wants("settings") {
            for entry in self.config_store.list_all().await? {
                if validate_setting_key_value(&entry.key, &entry.value).is_ok() {
                    bundle.settings.push(ExportedSetting {
                        key: entry.key,
                        value: strip_secret_fields(&entry.value),
                    });
                }
            }
        }

        bundle.checksum_sha256 = compute_bundle_checksum(&bundle)?;

        self.audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "bundle.exported".to_string(),
                target_resource: "import_export".to_string(),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({
                    "profiles": bundle.permission_profiles.len(),
                    "roles": bundle.agent_roles.len(),
                    "agents": bundle.agents.len(),
                    "skills": bundle.skills.len(),
                    "workflows": bundle.workflows.len(),
                    "settings": bundle.settings.len(),
                    "checksum_sha256": bundle.checksum_sha256,
                }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await?;

        Ok(bundle)
    }

    /// Validate and import a `PortableBundle` (`FR-L6-002`, `AC-L6-001`).
    /// Never imports plaintext secrets (`I4`), never auto-enables elevated permissions or imported skills (`C6`, `I1`-`I3`).
    pub async fn import_bundle(
        &self,
        input: ImportBundleInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<ImportBundleReport> {
        let bundle = &input.bundle;
        if bundle.bundle_kind != CURRENT_BUNDLE_KIND
            || bundle.bundle_version != CURRENT_BUNDLE_VERSION
        {
            return Err(CraftoriaError::validation(
                "INCOMPATIBLE_BUNDLE_VERSION",
                format!(
                    "unsupported bundle '{}/{}'; expected '{}/{}'",
                    bundle.bundle_kind,
                    bundle.bundle_version,
                    CURRENT_BUNDLE_KIND,
                    CURRENT_BUNDLE_VERSION
                ),
            ));
        }

        if !bundle.checksum_sha256.trim().is_empty() {
            let expected = compute_bundle_checksum(bundle)?;
            if bundle.checksum_sha256.trim() != expected {
                return Err(CraftoriaError::validation(
                    "BUNDLE_CHECKSUM_MISMATCH",
                    "bundle checksum verification failed",
                ));
            }
        }

        // Security check (`I4`): Reject bundles containing secret-looking fields/values anywhere.
        let bundle_json = serde_json::to_value(bundle)
            .map_err(|e| CraftoriaError::Internal(format!("serialize bundle check: {e}")))?;
        if contains_forbidden_secret_field(&bundle_json) {
            return Err(CraftoriaError::forbidden(
                "SECRET_IN_BUNDLE_FORBIDDEN",
                "imported bundle must not contain secrets, API keys, passwords, or vault tokens (I4)",
            ));
        }
        for s in &bundle.settings {
            validate_setting_key_value(&s.key, &s.value)?;
        }

        // Pre-validate schemas and inspect elevated permission escalation (`FR-L6-002`, `AC-L6-001`).
        let mut elevated_profiles = Vec::new();
        for p in &bundle.permission_profiles {
            validate_permission_rules(&p.rules)?;
            if DefaultRiskPolicy::from_db(&p.default_risk_policy).is_none() {
                return Err(CraftoriaError::validation(
                    "INVALID_RISK_POLICY",
                    format!(
                        "invalid default_risk_policy '{}' in profile '{}'",
                        p.default_risk_policy, p.name
                    ),
                ));
            }
            if !p.is_builtin && is_elevated_profile(&p.rules, &p.default_risk_policy) {
                elevated_profiles.push(p.name.clone());
            }
        }

        for wf in &bundle.workflows {
            if wf.name.trim().is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_WORKFLOW",
                    "workflow name cannot be empty",
                ));
            }
            let Some(steps) = wf.definition_json.get("steps").and_then(|s| s.as_array()) else {
                return Err(CraftoriaError::validation(
                    "INVALID_WORKFLOW_SCHEMA",
                    format!("workflow '{}' missing definition_json.steps array", wf.name),
                ));
            };
            if steps.is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_WORKFLOW_SCHEMA",
                    format!("workflow '{}' steps cannot be empty", wf.name),
                ));
            }
        }

        // Pre-validate every skill via `C6` before applying mutations.
        for sk in &bundle.skills {
            let (parsed_opt, report) = self
                .skills
                .validator()
                .validate_markdown(&sk.content_markdown, None)
                .await?;
            if parsed_opt.is_none() || !report.valid {
                return Err(CraftoriaError::validation(
                    "IMPORTED_SKILL_INVALID",
                    format!("imported skill '{}' failed C6 validation", sk.name),
                ));
            }
        }

        if !input.confirm_permissions
            && (!elevated_profiles.is_empty() || input.conflict_policy == ConflictPolicy::Overwrite)
        {
            return Err(CraftoriaError::forbidden(
                "IMPORT_CONFIRMATION_REQUIRED",
                format!(
                    "bundle requires explicit user confirmation before activating elevated permission profiles ({:?}) or overwriting existing items",
                    elevated_profiles
                ),
            ));
        }

        let mut report = ImportBundleReport {
            imported_profiles: 0,
            imported_roles: 0,
            imported_agents: 0,
            imported_skills: 0,
            imported_workflows: 0,
            imported_settings: 0,
            skipped: Vec::new(),
            renamed: Vec::new(),
            overwritten: Vec::new(),
            skills_pending_approval: Vec::new(),
        };

        // 1. Permission Profiles (`I1`)
        let mut profile_id_map: HashMap<String, String> = HashMap::new();
        for p in &bundle.permission_profiles {
            let existing: Option<(String, i64)> = sqlx::query_as(
                "SELECT id, is_builtin FROM permission_profiles WHERE name = ? OR id = ?",
            )
            .bind(&p.name)
            .bind(&p.id)
            .fetch_optional(self.db.read_pool())
            .await?;

            if let Some((ex_id, ex_is_builtin)) = existing {
                if ex_is_builtin == 1 {
                    if matches!(input.conflict_policy, ConflictPolicy::Overwrite) && !p.is_builtin {
                        return Err(CraftoriaError::forbidden(
                            "BUILTIN_RESOURCE_IMMUTABLE",
                            format!("cannot overwrite built-in permission profile '{}'", p.name),
                        ));
                    }
                    profile_id_map.insert(p.id.clone(), ex_id);
                    report.skipped.push(format!("profile:{}", p.name));
                    continue;
                }
                if p.is_builtin {
                    profile_id_map.insert(p.id.clone(), ex_id);
                    report.skipped.push(format!("profile:{}", p.name));
                    continue;
                }
                match input.conflict_policy {
                    ConflictPolicy::Skip => {
                        profile_id_map.insert(p.id.clone(), ex_id);
                        report.skipped.push(format!("profile:{}", p.name));
                        continue;
                    }
                    ConflictPolicy::Overwrite => {
                        let rules_str = serde_json::to_string(&p.rules).unwrap_or_default();
                        let mut tx = self.db.begin_write().await?;
                        let res = sqlx::query(
                            "UPDATE permission_profiles SET description = ?, rules_json = ?, default_risk_policy = ?, updated_at = ? WHERE id = ? AND is_builtin = 0",
                        )
                        .bind(&p.description)
                        .bind(&rules_str)
                        .bind(&p.default_risk_policy)
                        .bind(now_utc_iso())
                        .bind(&ex_id)
                        .execute(&mut *tx)
                        .await?;
                        tx.commit().await?;
                        if res.rows_affected() == 0 {
                            return Err(CraftoriaError::forbidden(
                                "BUILTIN_RESOURCE_IMMUTABLE",
                                format!(
                                    "cannot overwrite built-in permission profile '{}'",
                                    p.name
                                ),
                            ));
                        }
                        profile_id_map.insert(p.id.clone(), ex_id);
                        report.imported_profiles += 1;
                        report.overwritten.push(format!("profile:{}", p.name));
                        continue;
                    }
                    ConflictPolicy::Rename => {}
                }
            } else if p.is_builtin {
                profile_id_map.insert(p.id.clone(), p.id.clone());
                continue;
            }

            let new_pid = format!("prof_{}", new_id());
            let new_name = if sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM permission_profiles WHERE name = ?",
            )
            .bind(&p.name)
            .fetch_one(self.db.read_pool())
            .await?
                > 0
            {
                let rn = format!("{}-{}", p.name, &new_id()[..6]);
                report.renamed.push(format!("profile:{}->{rn}", p.name));
                rn
            } else {
                p.name.clone()
            };

            let rules_str = serde_json::to_string(&p.rules).unwrap_or_default();
            let now = now_utc_iso();
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                r#"
                INSERT INTO permission_profiles (
                    id, name, description, rules_json, default_risk_policy, is_builtin, created_at, updated_at
                ) VALUES (?, ?, ?, ?, ?, 0, ?, ?)
                "#,
            )
            .bind(&new_pid)
            .bind(&new_name)
            .bind(&p.description)
            .bind(&rules_str)
            .bind(&p.default_risk_policy)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            profile_id_map.insert(p.id.clone(), new_pid);
            report.imported_profiles += 1;
        }

        // 2. Agent Roles (`E4`)
        let existing_roles = self.agents.list_roles().await?;
        let mut role_id_map: HashMap<String, String> = HashMap::new();
        for r in &bundle.agent_roles {
            if let Some(ex) = existing_roles
                .iter()
                .find(|er| er.name == r.name || er.id == r.id)
            {
                if ex.is_builtin {
                    if matches!(input.conflict_policy, ConflictPolicy::Overwrite) && !r.is_builtin {
                        return Err(CraftoriaError::forbidden(
                            "BUILTIN_RESOURCE_IMMUTABLE",
                            format!("cannot overwrite built-in agent role '{}'", r.name),
                        ));
                    }
                    role_id_map.insert(r.id.clone(), ex.id.clone());
                    report.skipped.push(format!("role:{}", r.name));
                    continue;
                }
                if r.is_builtin {
                    role_id_map.insert(r.id.clone(), ex.id.clone());
                    report.skipped.push(format!("role:{}", r.name));
                    continue;
                }
                match input.conflict_policy {
                    ConflictPolicy::Skip => {
                        role_id_map.insert(r.id.clone(), ex.id.clone());
                        report.skipped.push(format!("role:{}", r.name));
                        continue;
                    }
                    ConflictPolicy::Overwrite => {
                        let mapped_prof = r.default_profile_id.as_ref().and_then(|pid| {
                            profile_id_map
                                .get(pid)
                                .cloned()
                                .or_else(|| Some(pid.clone()))
                        });
                        self.agents
                            .update_role(
                                &ex.id,
                                crate::agent::domain::UpdateRoleInput {
                                    name: None,
                                    description: Some(r.description.clone()),
                                    system_prompt: Some(r.system_prompt.clone()),
                                    default_model_id: Some(r.default_model_id.clone()),
                                    default_profile_id: Some(mapped_prof),
                                    allowed_tools: Some(r.allowed_tools.clone()),
                                },
                            )
                            .await?;
                        role_id_map.insert(r.id.clone(), ex.id.clone());
                        report.imported_roles += 1;
                        report.overwritten.push(format!("role:{}", r.name));
                        continue;
                    }
                    ConflictPolicy::Rename => {}
                }
            } else if r.is_builtin {
                role_id_map.insert(r.id.clone(), r.id.clone());
                continue;
            }

            let new_name = if existing_roles.iter().any(|er| er.name == r.name) {
                let rn = format!("{}-{}", r.name, &new_id()[..6]);
                report.renamed.push(format!("role:{}->{rn}", r.name));
                rn
            } else {
                r.name.clone()
            };
            let mapped_prof = r.default_profile_id.as_ref().and_then(|pid| {
                profile_id_map
                    .get(pid)
                    .cloned()
                    .or_else(|| Some(pid.clone()))
            });
            let created = self
                .agents
                .create_role(CreateRoleInput {
                    name: new_name,
                    description: r.description.clone(),
                    system_prompt: r.system_prompt.clone(),
                    default_model_id: r.default_model_id.clone(),
                    default_profile_id: mapped_prof,
                    allowed_tools: r.allowed_tools.clone(),
                })
                .await?;
            role_id_map.insert(r.id.clone(), created.id);
            report.imported_roles += 1;
        }

        // 3. Agents (`E5`)
        let existing_agents = self.agents.list_agents(None).await?;
        for ag in &bundle.agents {
            let role_id = role_id_map
                .get(&ag.role_id)
                .cloned()
                .unwrap_or_else(|| ag.role_id.clone());
            let prof_id = profile_id_map
                .get(&ag.permission_profile_id)
                .cloned()
                .unwrap_or_else(|| ag.permission_profile_id.clone());

            if let Some(ex) = existing_agents.iter().find(|ea| ea.name == ag.name) {
                match input.conflict_policy {
                    ConflictPolicy::Skip => {
                        report.skipped.push(format!("agent:{}", ag.name));
                        continue;
                    }
                    ConflictPolicy::Overwrite => {
                        self.agents
                            .update_agent_extended(
                                &ex.id,
                                crate::agent::domain::UpdateAgentExtendedInput {
                                    name: None,
                                    role_id: Some(role_id),
                                    workspace_id: None,
                                    permission_profile_id: Some(prof_id),
                                    preferred_model_id: Some(ag.preferred_model_id.clone()),
                                    config_json: Some(strip_secret_fields(&ag.config_json)),
                                    enabled: Some(ag.enabled),
                                },
                                actor_id,
                                Some(correlation_id),
                            )
                            .await?;
                        report.imported_agents += 1;
                        report.overwritten.push(format!("agent:{}", ag.name));
                        continue;
                    }
                    ConflictPolicy::Rename => {}
                }
            }

            let new_name = if existing_agents.iter().any(|ea| ea.name == ag.name) {
                let rn = format!("{}-{}", ag.name, &new_id()[..6]);
                report.renamed.push(format!("agent:{}->{rn}", ag.name));
                rn
            } else {
                ag.name.clone()
            };
            let _created = self
                .agents
                .create_agent(CreateAgentInput {
                    name: new_name,
                    role_id,
                    workspace_id: None,
                    permission_profile_id: prof_id,
                    preferred_model_id: ag.preferred_model_id.clone(),
                    config_json: strip_secret_fields(&ag.config_json),
                })
                .await?;
            report.imported_agents += 1;
        }

        // 4. Skills (`C5`, `C6`): Imported skills ALWAYS stay `enabled = false` & `approval_status = 'pending'`.
        let existing_skills = self
            .skills
            .list_and_search(SkillDiscoveryQuery {
                limit: 200,
                ..Default::default()
            })
            .await?;
        let existing_skill_names: HashSet<String> =
            existing_skills.into_iter().map(|h| h.skill.name).collect();

        for sk in &bundle.skills {
            if existing_skill_names.contains(&sk.name) {
                match input.conflict_policy {
                    ConflictPolicy::Skip => {
                        report.skipped.push(format!("skill:{}", sk.name));
                        continue;
                    }
                    ConflictPolicy::Overwrite => {
                        let updated = self
                            .skills
                            .update_skill(
                                actor_id,
                                &sk.name,
                                UpdateSkillInput {
                                    enabled: Some(false),
                                    content_markdown: Some(sk.content_markdown.clone()),
                                    approval_status: None,
                                    confirm_permissions: false,
                                },
                                correlation_id,
                            )
                            .await?;
                        report.imported_skills += 1;
                        report.overwritten.push(format!("skill:{}", sk.name));
                        report.skills_pending_approval.push(updated.name);
                        continue;
                    }
                    ConflictPolicy::Rename => {
                        let rn = format!("{}-{}", sk.name, &new_id()[..6]);
                        let rewritten_md =
                            rewrite_frontmatter_skill_name(&sk.content_markdown, &rn);
                        let outcome = self
                            .skills
                            .install_skill(
                                "user",
                                Some(actor_id),
                                InstallSkillInput {
                                    name: Some(rn.clone()),
                                    source_type: SkillSourceType::Imported,
                                    content_markdown: rewritten_md,
                                    resources: Vec::new(),
                                    task_id: None,
                                },
                                None,
                                correlation_id,
                            )
                            .await?;
                        report.imported_skills += 1;
                        report.renamed.push(format!("skill:{}->{rn}", sk.name));
                        report.skills_pending_approval.push(outcome.skill.name);
                        continue;
                    }
                }
            }

            let outcome = self
                .skills
                .install_skill(
                    "user",
                    Some(actor_id),
                    InstallSkillInput {
                        name: Some(sk.name.clone()),
                        source_type: SkillSourceType::Imported,
                        content_markdown: sk.content_markdown.clone(),
                        resources: Vec::new(),
                        task_id: None,
                    },
                    None,
                    correlation_id,
                )
                .await?;
            report.imported_skills += 1;
            report.skills_pending_approval.push(outcome.skill.name);
        }

        // 5. Workflows (`M6` metadata)
        for wf in &bundle.workflows {
            let ex_id: Option<String> =
                sqlx::query_scalar("SELECT id FROM workflows WHERE name = ?")
                    .bind(&wf.name)
                    .fetch_optional(self.db.read_pool())
                    .await?;
            if let Some(ref existing_wf_id) = ex_id {
                match input.conflict_policy {
                    ConflictPolicy::Skip => {
                        report.skipped.push(format!("workflow:{}", wf.name));
                        continue;
                    }
                    ConflictPolicy::Overwrite => {
                        let def_str =
                            serde_json::to_string(&strip_secret_fields(&wf.definition_json))
                                .unwrap_or_else(|_| "{}".into());
                        let mut tx = self.db.begin_write().await?;
                        sqlx::query(
                            "UPDATE workflows SET version = ?, description = ?, definition_json = ?, enabled = ?, updated_at = ? WHERE id = ?",
                        )
                        .bind(wf.version.max(1))
                        .bind(&wf.description)
                        .bind(&def_str)
                        .bind(if wf.enabled { 1i64 } else { 0i64 })
                        .bind(now_utc_iso())
                        .bind(&existing_wf_id)
                        .execute(&mut *tx)
                        .await?;
                        tx.commit().await?;
                        report.imported_workflows += 1;
                        report.overwritten.push(format!("workflow:{}", wf.name));
                        continue;
                    }
                    ConflictPolicy::Rename => {}
                }
            }

            let final_name = if ex_id.is_some() {
                let rn = format!("{}-{}", wf.name, &new_id()[..6]);
                report.renamed.push(format!("workflow:{}->{rn}", wf.name));
                rn
            } else {
                wf.name.clone()
            };
            let def_str = serde_json::to_string(&strip_secret_fields(&wf.definition_json))
                .unwrap_or_else(|_| "{}".into());
            let now = now_utc_iso();
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                r#"
                INSERT INTO workflows (id, name, version, description, definition_json, enabled, created_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                "#,
            )
            .bind(format!("wf_{}", new_id()))
            .bind(&final_name)
            .bind(wf.version.max(1))
            .bind(&wf.description)
            .bind(&def_str)
            .bind(if wf.enabled { 1i64 } else { 0i64 })
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            report.imported_workflows += 1;
        }

        // 6. Non-secret runtime settings (`L5`)
        if !bundle.settings.is_empty() {
            let mut map = BTreeMap::new();
            for s in &bundle.settings {
                map.insert(s.key.clone(), strip_secret_fields(&s.value));
            }
            let updated = self
                .config_store
                .patch_many(&map, actor_id, correlation_id)
                .await?;
            report.imported_settings = updated.len();
        }

        self.audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "bundle.imported".to_string(),
                target_resource: "import_export".to_string(),
                outcome: "allow".to_string(),
                metadata: serde_json::to_value(&report).unwrap_or_default(),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await?;

        Ok(report)
    }
}

fn compute_bundle_checksum(bundle: &PortableBundle) -> Result<String> {
    let mut clone = bundle.clone();
    clone.checksum_sha256.clear();
    let canonical = serde_json::to_vec(&clone)
        .map_err(|e| CraftoriaError::Internal(format!("serialize bundle checksum: {e}")))?;
    let mut hasher = Sha256::new();
    hasher.update(&canonical);
    Ok(hex::encode(hasher.finalize()))
}

fn strip_secret_fields(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut clean = serde_json::Map::new();
            for (k, v) in map {
                let kl = k.to_ascii_lowercase();
                if kl.contains("api_key")
                    || kl.contains("secret")
                    || kl.contains("password")
                    || kl.contains("private_key")
                    || kl.contains("bearer_token")
                    || kl.contains("auth_token")
                {
                    continue;
                }
                clean.insert(k.clone(), strip_secret_fields(v));
            }
            Value::Object(clean)
        }
        Value::Array(items) => Value::Array(items.iter().map(strip_secret_fields).collect()),
        other => other.clone(),
    }
}

fn contains_forbidden_secret_field(val: &Value) -> bool {
    match val {
        Value::String(s) => {
            let t = s.trim();
            t.starts_with("sk-")
                || t.starts_with("sk_ant_")
                || t.starts_with("ghp_")
                || t.starts_with("xoxb-")
                || t.starts_with("-----BEGIN ")
        }
        Value::Array(arr) => arr.iter().any(contains_forbidden_secret_field),
        Value::Object(map) => map.iter().any(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            (kl == "api_key"
                || kl == "password"
                || kl == "secret_value"
                || kl == "master_key"
                || kl == "vault_key")
                || contains_forbidden_secret_field(v)
        }),
        _ => false,
    }
}

fn is_elevated_profile(rules: &PermissionRules, risk_policy: &str) -> bool {
    if risk_policy == "auto_low" {
        return true;
    }
    rules
        .allow
        .iter()
        .any(|pat| ELEVATED_TOOLS.iter().any(|e| *e == pat))
}

fn rewrite_frontmatter_skill_name(md: &str, new_name: &str) -> String {
    let mut lines: Vec<String> = md.lines().map(ToString::to_string).collect();
    let mut in_fm = false;
    for line in &mut lines {
        let trim = line.trim();
        if trim == "---" {
            if !in_fm {
                in_fm = true;
                continue;
            } else {
                break;
            }
        }
        if in_fm && trim.starts_with("name:") {
            *line = format!("name: {new_name}");
            break;
        }
    }
    let mut joined = lines.join("\n");
    if md.ends_with('\n') {
        joined.push('\n');
    }
    joined
}
