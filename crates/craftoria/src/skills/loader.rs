use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::RwLock;
use tracing::warn;

use crate::agent::AgentRepository;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::PermissionEvaluator;
use crate::security::redaction::SecretRedactor;
use crate::skills::discovery::SkillDiscovery;
use crate::skills::model::{
    SkillApprovalStatus, SkillLoadScope, SkillRecord, SkillTier1Summary, SkillTier2Payload,
    SkillTier3Resource, SkillValidationStatus, ValidationFinding, ValidationSeverity,
};
use crate::skills::parser::{parse_skill_markdown, resolve_in_skill_dir, scan_skill_resources};
use crate::skills::repository::SkillRepository;
use crate::skills::validator::SkillValidator;

#[derive(Debug, Clone)]
struct ActiveSkillEntry {
    skill_id: String,
    payload: SkillTier2Payload,
}

/// Manages `C2` Dynamic Loading and `C3` Progressive Disclosure across Tier 1 (index),
/// Tier 2 (full `SKILL.md` instructions + resource index), and Tier 3 (on-demand files).
#[derive(Clone)]
pub struct SkillLoader {
    repo: SkillRepository,
    discovery: SkillDiscovery,
    validator: SkillValidator,
    agents: AgentRepository,
    permissions: PermissionEvaluator,
    audit: AuditLogger,
    redactor: SecretRedactor,
    events: EventBus,
    skills_root: PathBuf,
    max_active_per_scope: usize,
    max_skill_file_bytes: usize,
    max_resource_bytes: usize,
    active: Arc<RwLock<HashMap<String, Vec<ActiveSkillEntry>>>>,
}

impl SkillLoader {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repo: SkillRepository,
        discovery: SkillDiscovery,
        validator: SkillValidator,
        agents: AgentRepository,
        permissions: PermissionEvaluator,
        audit: AuditLogger,
        redactor: SecretRedactor,
        events: EventBus,
        skills_root: PathBuf,
        max_active_per_scope: usize,
        max_skill_file_bytes: usize,
        max_resource_bytes: usize,
    ) -> Self {
        Self {
            repo,
            discovery,
            validator,
            agents,
            permissions,
            audit,
            redactor,
            events,
            skills_root,
            max_active_per_scope: max_active_per_scope.max(1),
            max_skill_file_bytes,
            max_resource_bytes,
            active: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Tier 1 (`C3`, `FR-C3-001`): concise index of enabled, valid, approved,
    /// and permission-compatible skills for `agent_id`. Never loads `SKILL.md` bodies.
    pub async fn tier1_summaries_for_agent(
        &self,
        agent_id: &str,
    ) -> Result<Vec<SkillTier1Summary>> {
        let hits = self
            .discovery
            .discover_for_agent(agent_id, None, None, None, 100)
            .await?;
        Ok(hits.into_iter().map(|h| h.summary).collect())
    }

    /// Tier 2 (`C2`, `FR-C2-002`): dynamically load a validated, approved, and enabled skill
    /// into the active session/task scope, enforcing `I1`/`I2` and handling missing files safely.
    pub async fn load_skill(
        &self,
        scope: &SkillLoadScope,
        agent_id: &str,
        skill_id_or_name: &str,
        correlation_id: &str,
    ) -> Result<SkillTier2Payload> {
        let skill = self
            .repo
            .get_by_id_or_name(skill_id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{skill_id_or_name}' does not exist"),
                )
            })?;

        self.ensure_skill_loadable(&skill, agent_id, correlation_id)
            .await?;

        let payload = self.read_tier2_payload(&skill, correlation_id).await?;

        {
            let key = scope.key();
            let mut guard = self.active.write().await;
            let list = guard.entry(key).or_default();
            if let Some(pos) = list.iter().position(|e| e.skill_id == skill.id) {
                list.remove(pos);
            }
            if list.len() >= self.max_active_per_scope {
                list.remove(0);
            }
            list.push(ActiveSkillEntry {
                skill_id: skill.id.clone(),
                payload: payload.clone(),
            });
        }

        self.events.publish(EventEnvelope::new(
            "skill.loaded",
            "skills-svc",
            SourceDomain::Agent,
            skill.id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "skill_id": skill.id,
                "name": skill.name,
                "agent_id": agent_id,
                "scope": scope.key(),
            }),
        ));

        Ok(payload)
    }

    /// Unload a single skill from an active session/task (`FR-C2-003`).
    pub async fn unload_skill(
        &self,
        scope: &SkillLoadScope,
        skill_id_or_name: &str,
        correlation_id: &str,
    ) -> Result<bool> {
        let resolved_id = self
            .repo
            .get_by_id_or_name(skill_id_or_name)
            .await?
            .map(|s| s.id);

        let removed = {
            let key = scope.key();
            let mut guard = self.active.write().await;
            if let Some(list) = guard.get_mut(&key) {
                let before = list.len();
                list.retain(|e| {
                    e.skill_id != skill_id_or_name
                        && e.payload.name != skill_id_or_name
                        && resolved_id.as_deref() != Some(e.skill_id.as_str())
                });
                let did_remove = list.len() < before;
                if list.is_empty() {
                    guard.remove(&key);
                }
                did_remove
            } else {
                false
            }
        };

        if removed {
            self.events.publish(EventEnvelope::new(
                "skill.unloaded",
                "skills-svc",
                SourceDomain::Agent,
                resolved_id.unwrap_or_else(|| skill_id_or_name.to_string()),
                correlation_id.to_string(),
                None,
                serde_json::json!({
                    "skill": skill_id_or_name,
                    "scope": scope.key(),
                }),
            ));
        }

        Ok(removed)
    }

    /// Unload all active skills from a scope (e.g. when a task finishes, `FR-C2-003`).
    pub async fn unload_scope(&self, scope: &SkillLoadScope) -> usize {
        let mut guard = self.active.write().await;
        guard.remove(&scope.key()).map(|v| v.len()).unwrap_or(0)
    }

    /// Unload a deleted or disabled skill across every active scope.
    pub async fn evict_skill_globally(&self, skill_id: &str) {
        let mut guard = self.active.write().await;
        guard.retain(|_, list| {
            list.retain(|e| e.skill_id != skill_id);
            !list.is_empty()
        });
    }

    /// List currently loaded Tier 2 skill payloads for a scope.
    pub async fn list_loaded(&self, scope: &SkillLoadScope) -> Vec<SkillTier2Payload> {
        let guard = self.active.read().await;
        guard
            .get(&scope.key())
            .map(|list| list.iter().map(|e| e.payload.clone()).collect())
            .unwrap_or_default()
    }

    /// Resolve active Tier 2 skills for `A4` context assembly:
    /// 1. Any skills explicitly activated in `Task(task_id)` or `Session(session_id)`.
    /// 2. Any skills explicitly selected in `prompt` via `/skill <name>`, `$<name>`,
    ///    or an explicit frontmatter `triggers` phrase match (`C2`).
    ///
    /// Ordinary prompts without activation or explicit trigger load ZERO full bodies (`AC-C2-001`, `AC-C3-001`).
    pub async fn load_active_for_context(
        &self,
        agent_id: &str,
        session_id: Option<&str>,
        task_id: Option<&str>,
        prompt: &str,
        max_skills: usize,
    ) -> Result<Vec<SkillTier2Payload>> {
        if max_skills == 0 {
            return Ok(Vec::new());
        }

        let mut selected: Vec<SkillTier2Payload> = Vec::new();
        let mut seen_ids: Vec<String> = Vec::new();

        // 1. Check explicit prompt invocations or declared triggers (`C2`).
        let candidates = self
            .discovery
            .discover_for_agent(agent_id, None, None, None, 100)
            .await?;
        let prompt_lower = prompt.to_lowercase();
        let target_scope = task_id
            .map(|t| SkillLoadScope::Task(t.to_string()))
            .or_else(|| session_id.map(|s| SkillLoadScope::Session(s.to_string())));

        for hit in candidates {
            if selected.len() >= max_skills {
                break;
            }
            if matches_explicit_trigger(&hit.skill, &prompt_lower)
                && let Some(ref scope) = target_scope
                && let Ok(payload) = self
                    .load_skill(scope, agent_id, &hit.skill.id, "ctx_trigger")
                    .await
            {
                seen_ids.push(payload.id.clone());
                selected.push(payload);
            }
        }

        // 2. Include previously activated skills in Task then Session scope, re-verifying DB state!
        let mut scope_keys = Vec::new();
        if let Some(tid) = task_id {
            scope_keys.push(SkillLoadScope::Task(tid.to_string()));
        }
        if let Some(sid) = session_id {
            scope_keys.push(SkillLoadScope::Session(sid.to_string()));
        }

        for scope in scope_keys {
            let entries = self.list_loaded(&scope).await;
            for entry in entries {
                if selected.len() >= max_skills {
                    break;
                }
                if seen_ids.contains(&entry.id) {
                    continue;
                }
                // Re-verify persisted enabled/valid/approved & profile state in case a skill
                // was disabled, invalidated, or deleted mid-session.
                let Some(skill) = self.repo.get_by_id(&entry.id).await? else {
                    self.evict_skill_globally(&entry.id).await;
                    continue;
                };
                if self
                    .ensure_skill_loadable(&skill, agent_id, "ctx_recheck")
                    .await
                    .is_err()
                {
                    self.evict_skill_globally(&entry.id).await;
                    continue;
                }
                seen_ids.push(entry.id.clone());
                selected.push(entry);
            }
        }

        Ok(selected)
    }

    /// Tier 3 (`C3`, `FR-C3-002`): read an auxiliary reference or script file strictly inside
    /// an enabled, validated, approved, and profile-compatible skill directory.
    pub async fn read_skill_resource(
        &self,
        agent_id: &str,
        skill_id_or_name: &str,
        relative_path: &str,
        max_bytes: Option<usize>,
        correlation_id: &str,
    ) -> Result<SkillTier3Resource> {
        let skill = self
            .repo
            .get_by_id_or_name(skill_id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{skill_id_or_name}' does not exist"),
                )
            })?;

        self.ensure_skill_loadable(&skill, agent_id, correlation_id)
            .await?;

        let skill_dir = self.skill_dir_for(&skill)?;
        let safe_path = resolve_in_skill_dir(&skill_dir, relative_path, false)?;
        let meta = tokio::fs::metadata(&safe_path).await.map_err(|e| {
            CraftoriaError::not_found(
                "SKILL_RESOURCE_NOT_FOUND",
                format!("cannot stat resource '{relative_path}': {e}"),
            )
        })?;
        if !meta.is_file() {
            return Err(CraftoriaError::validation(
                "INVALID_SKILL_RESOURCE",
                format!("resource '{relative_path}' is not a regular file"),
            ));
        }

        let bytes = tokio::fs::read(&safe_path).await.map_err(|e| {
            CraftoriaError::Internal(format!(
                "failed to read skill resource '{relative_path}': {e}"
            ))
        })?;

        let cap = max_bytes
            .unwrap_or(self.max_resource_bytes)
            .min(self.max_resource_bytes);
        let truncated = bytes.len() > cap;
        let slice = if truncated { &bytes[..cap] } else { &bytes[..] };
        let content = self.redactor.redact_str(&String::from_utf8_lossy(slice));

        Ok(SkillTier3Resource {
            skill_id: skill.id,
            skill_name: skill.name,
            relative_path: relative_path.to_string(),
            content,
            truncated,
        })
    }

    async fn ensure_skill_loadable(
        &self,
        skill: &SkillRecord,
        agent_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        if skill.validation_status != SkillValidationStatus::Valid {
            return Err(CraftoriaError::validation(
                "SKILL_NOT_VALIDATED",
                format!(
                    "skill '{}' is not validated ({:?})",
                    skill.name, skill.validation_status
                ),
            ));
        }
        if skill.approval_status != SkillApprovalStatus::Approved {
            return Err(CraftoriaError::validation(
                "SKILL_NOT_APPROVED",
                format!(
                    "skill '{}' is awaiting approval and cannot be loaded",
                    skill.name
                ),
            ));
        }
        if !skill.enabled {
            return Err(CraftoriaError::validation(
                "SKILL_DISABLED",
                format!("skill '{}' is disabled", skill.name),
            ));
        }

        let agent = self.agents.get_agent(agent_id).await?.ok_or_else(|| {
            CraftoriaError::not_found("AGENT_NOT_FOUND", format!("agent '{agent_id}' not found"))
        })?;
        let profile = self
            .permissions
            .load_profile(&agent.permission_profile_id)
            .await?;

        if !self
            .validator
            .is_compatible_with_profile(skill, profile.as_ref())
            .await?
        {
            let _ = self
                .audit
                .record(AuditEntry {
                    actor_type: "agent".to_string(),
                    actor_id: Some(agent_id.to_string()),
                    action: "skill_load_denied".to_string(),
                    target_resource: format!("skill:{}", skill.name),
                    outcome: "deny".to_string(),
                    metadata: serde_json::json!({
                        "skill_id": skill.id,
                        "profile_id": agent.permission_profile_id,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                })
                .await;

            return Err(CraftoriaError::forbidden(
                "SKILL_PERMISSION_DENIED",
                format!(
                    "skill '{}' requires tools or permissions not granted by agent profile",
                    skill.name
                ),
            ));
        }

        Ok(())
    }

    async fn read_tier2_payload(
        &self,
        skill: &SkillRecord,
        correlation_id: &str,
    ) -> Result<SkillTier2Payload> {
        let skill_dir = self.skill_dir_for(skill)?;
        let safe_file = match resolve_in_skill_dir(&skill_dir, "SKILL.md", false) {
            Ok(p) => p,
            Err(err) => {
                self.mark_missing_or_corrupt_on_load(skill, &err.client_message(), correlation_id)
                    .await;
                return Err(CraftoriaError::validation(
                    "SKILL_FILE_MISSING",
                    format!(
                        "SKILL.md for '{}' is missing or inaccessible on disk; skill marked invalid",
                        skill.name
                    ),
                ));
            }
        };

        let raw = match tokio::fs::read_to_string(&safe_file).await {
            Ok(content) => content,
            Err(err) => {
                let msg = format!("failed reading SKILL.md on disk: {err}");
                self.mark_missing_or_corrupt_on_load(skill, &msg, correlation_id)
                    .await;
                return Err(CraftoriaError::validation("SKILL_FILE_MISSING", msg));
            }
        };

        let parsed = match parse_skill_markdown(&raw, self.max_skill_file_bytes) {
            Ok(doc) => doc,
            Err(fail) => {
                let err = fail.into_error();
                self.mark_missing_or_corrupt_on_load(skill, &err.client_message(), correlation_id)
                    .await;
                return Err(err);
            }
        };

        let resources = scan_skill_resources(&skill_dir)?;

        Ok(SkillTier2Payload {
            id: skill.id.clone(),
            name: skill.name.clone(),
            version: parsed.version,
            description: parsed.description,
            source_type: skill.source_type,
            instructions: self.redactor.redact_str(&parsed.instructions),
            resources,
            required_tools: parsed.required_tools,
            metadata_json: skill.metadata_json.clone(),
        })
    }

    fn skill_dir_for(&self, skill: &SkillRecord) -> Result<PathBuf> {
        let file_path = Path::new(&skill.file_path);
        let dir = file_path.parent().ok_or_else(|| {
            CraftoriaError::validation(
                "INVALID_SKILL_PATH",
                "skill file_path has no parent directory",
            )
        })?;
        // Ensure managed skills stay inside canonical `skills_root` if `skills_root` exists.
        if self.skills_root.exists() {
            let canon_root = std::fs::canonicalize(&self.skills_root)
                .map_err(|e| CraftoriaError::Internal(format!("canonicalize skills root: {e}")))?;
            if let Ok(canon_dir) = std::fs::canonicalize(dir)
                && !canon_dir.starts_with(&canon_root)
            {
                return Err(CraftoriaError::forbidden(
                    "SKILL_PATH_ESCAPE",
                    format!(
                        "skill '{}' directory escapes managed skills root",
                        skill.name
                    ),
                ));
            }
        }
        Ok(dir.to_path_buf())
    }

    /// Runtime safeguard (`C2` L1082): if a skill file disappears or becomes corrupt on disk,
    /// mark it `invalid` + disabled and notify the user without crashing the backend.
    async fn mark_missing_or_corrupt_on_load(
        &self,
        skill: &SkillRecord,
        reason: &str,
        correlation_id: &str,
    ) {
        warn!(skill_id = %skill.id, skill_name = %skill.name, reason = %reason, "skill missing/corrupt on load; marking invalid");

        let finding = ValidationFinding {
            code: "SKILL_FILE_MISSING".to_string(),
            severity: ValidationSeverity::Error,
            field: Some("file_path".to_string()),
            line: None,
            message: reason.to_string(),
        };
        let errs_val = serde_json::json!([finding]);

        if let Ok(mut tx) = self.repo.db().begin_write().await {
            let _ = self
                .repo
                .update_validation_in_tx(
                    &mut tx,
                    &skill.id,
                    SkillValidationStatus::Invalid,
                    Some(&errs_val),
                    true,
                )
                .await;

            let _ = sqlx::query(
                "INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at) VALUES (?, 'system', 'warning', ?, ?, ?, ?)",
            )
            .bind(format!("ntf_{}", new_id()))
            .bind(format!("Skill invalidated: {}", skill.name))
            .bind(self.redactor.redact_str(reason))
            .bind(&skill.id)
            .bind(now_utc_iso())
            .execute(&mut *tx)
            .await;

            let _ = self
                .audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "system".to_string(),
                        actor_id: None,
                        action: "skill_invalidated_on_load".to_string(),
                        target_resource: format!("skill:{}", skill.id),
                        outcome: "error".to_string(),
                        metadata: serde_json::json!({ "name": skill.name, "reason": reason }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await;

            let _ = tx.commit().await;
        }

        self.evict_skill_globally(&skill.id).await;
    }
}

fn matches_explicit_trigger(skill: &SkillRecord, prompt_lower: &str) -> bool {
    let name_lower = skill.name.to_lowercase();
    let slash_cmd = format!("/skill {name_lower}");
    let dollar_cmd = format!("${name_lower}");
    if contains_token_command(prompt_lower, &slash_cmd)
        || contains_token_command(prompt_lower, &dollar_cmd)
    {
        return true;
    }

    if let Some(triggers) = skill
        .metadata_json
        .get("triggers")
        .and_then(|v| v.as_array())
    {
        for tr in triggers.iter().filter_map(|v| v.as_str()) {
            let trimmed = tr.trim().to_lowercase();
            if trimmed.len() >= 3 && prompt_lower.contains(&trimmed) {
                return true;
            }
        }
    }

    false
}

fn contains_token_command(haystack: &str, needle: &str) -> bool {
    for (idx, _) in haystack.match_indices(needle) {
        let before_ok = idx == 0
            || haystack[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace());
        let after_idx = idx + needle.len();
        let after_ok = after_idx == haystack.len()
            || haystack[after_idx..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || matches!(c, ',' | '.' | ':' | ';'));
        if before_ok && after_ok {
            return true;
        }
    }
    false
}
