use std::path::{Path, PathBuf};

use crate::agent::AgentRepository;
use crate::core::config::SkillsConfig;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::{RiskTier, SourceDomain};
use crate::events::{EventBus, EventEnvelope};
use crate::security::approvals::ApprovalService;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::permissions::PermissionEvaluator;
use crate::security::redaction::SecretRedactor;
use crate::skills::discovery::SkillDiscovery;
use crate::skills::loader::SkillLoader;
use crate::skills::model::{
    InstallSkillInput, ParsedSkillDocument, SkillApprovalStatus, SkillDiscoveryHit,
    SkillDiscoveryQuery, SkillLoadScope, SkillRecord, SkillResourceFileInput, SkillSourceType,
    SkillTier1Summary, SkillTier2Payload, SkillTier3Resource, SkillValidationReport,
    SkillValidationStatus, UpdateSkillInput, ValidationFinding, ValidationSeverity,
};
use crate::skills::parser::{parse_skill_markdown, resolve_in_skill_dir, scan_skill_resources};
use crate::skills::repository::{InsertSkillRow, SkillRepository, compute_skill_request_hash};
use crate::skills::validator::SkillValidator;
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone)]
pub struct InstallSkillOutcome {
    pub skill: SkillRecord,
    pub report: SkillValidationReport,
    pub approval_id: Option<String>,
    pub created: bool,
}

#[derive(Debug, Clone)]
pub struct SkillDetails {
    pub skill: SkillRecord,
    pub content_markdown: Option<String>,
    pub resources: Vec<crate::skills::model::SkillResourceEntry>,
}

/// Primary domain service owning Craftoria Category C (`C1`–`C6`) and `M1` skill lifecycle.
#[derive(Clone)]
pub struct SkillService {
    db: Database,
    repo: SkillRepository,
    validator: SkillValidator,
    discovery: SkillDiscovery,
    loader: SkillLoader,
    audit: AuditLogger,
    redactor: SecretRedactor,
    events: EventBus,
    skills_root: PathBuf,
    max_skill_file_bytes: usize,
}

impl SkillService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Database,
        agents: AgentRepository,
        permissions: PermissionEvaluator,
        audit: AuditLogger,
        redactor: SecretRedactor,
        events: EventBus,
        skills_root: PathBuf,
        cfg: &SkillsConfig,
    ) -> Self {
        let repo = SkillRepository::new(db.clone());
        let validator = SkillValidator::new(db.clone(), redactor.clone(), cfg.max_skill_file_bytes);
        let discovery = SkillDiscovery::new(
            repo.clone(),
            validator.clone(),
            agents.clone(),
            permissions.clone(),
            cfg.tier1_max_description_chars,
        );
        let loader = SkillLoader::new(
            repo.clone(),
            discovery.clone(),
            validator.clone(),
            agents,
            permissions,
            audit.clone(),
            redactor.clone(),
            events.clone(),
            skills_root.clone(),
            cfg.max_active_skills_per_session,
            cfg.max_skill_file_bytes,
            cfg.max_resource_bytes,
        );

        Self {
            db,
            repo,
            validator,
            discovery,
            loader,
            audit,
            redactor,
            events,
            skills_root,
            max_skill_file_bytes: cfg.max_skill_file_bytes,
        }
    }

    pub fn discovery(&self) -> &SkillDiscovery {
        &self.discovery
    }

    pub fn loader(&self) -> &SkillLoader {
        &self.loader
    }

    pub fn validator(&self) -> &SkillValidator {
        &self.validator
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn skills_root(&self) -> &Path {
        &self.skills_root
    }

    /// Install, import, or create a custom or self-learned `SKILL.md` skill (`C5`, `M1`).
    /// Always runs `C6` validation and keeps `enabled = false` & `approval_status = pending` (`AC-C5-001`).
    pub async fn install_skill(
        &self,
        actor_type: &str,
        actor_id: Option<&str>,
        input: InstallSkillInput,
        idempotency_key: Option<&str>,
        correlation_id: &str,
    ) -> Result<InstallSkillOutcome> {
        if input.source_type == SkillSourceType::Builtin {
            return Err(CraftoriaError::forbidden(
                "CANNOT_CREATE_BUILTIN_SKILL",
                "built-in skills cannot be created via public install API",
            ));
        }

        let req_hash = compute_skill_request_hash(
            input.name.as_deref(),
            input.source_type,
            &input.content_markdown,
        );

        if let Some(idem) = idempotency_key.map(str::trim).filter(|k| !k.is_empty()) {
            if idem.len() > 128 {
                return Err(CraftoriaError::bad_request(
                    "INVALID_IDEMPOTENCY_KEY",
                    "Idempotency-Key must be <= 128 characters",
                ));
            }
            if let Some(existing) = self.repo.find_idempotency(idem, &req_hash).await? {
                let (_, report) = self
                    .validator
                    .validate_markdown(&input.content_markdown, None)
                    .await?;
                return Ok(InstallSkillOutcome {
                    skill: existing,
                    report,
                    approval_id: None,
                    created: false,
                });
            }
        }

        validate_resource_inputs(&input.resources)?;

        let (parsed_opt, report) = self
            .validator
            .validate_markdown(&input.content_markdown, None)
            .await?;

        let parsed = match parsed_opt {
            Some(doc) if report.valid => doc,
            _ => {
                return Err(validation_report_error(
                    "SKILL_VALIDATION_FAILED",
                    "SKILL.md failed C6 validation",
                    &report,
                ));
            }
        };

        if let Some(ref explicit_name) = input.name
            && explicit_name.trim() != parsed.name
        {
            return Err(CraftoriaError::validation_field(
                "SKILL_NAME_MISMATCH",
                "name",
                format!(
                    "request name '{}' does not match SKILL.md frontmatter name '{}'",
                    explicit_name.trim(),
                    parsed.name
                ),
                "Skill name mismatch between request and SKILL.md frontmatter.",
            ));
        }

        if self.repo.get_by_name(&parsed.name).await?.is_some() {
            return Err(CraftoriaError::conflict(
                "SKILL_NAME_CONFLICT",
                format!("skill '{}' already exists", parsed.name),
            ));
        }

        let skill_dir = self.managed_dir_for(input.source_type, &parsed.name)?;
        write_skill_dir_atomic(&skill_dir, &input.content_markdown, &input.resources)?;

        let scanned_resources = scan_skill_resources(&skill_dir)?;
        let metadata_json = build_metadata_json(&parsed, &report, &scanned_resources);
        let validation_errors_json = if report.findings.is_empty() {
            None
        } else {
            Some(serde_json::to_value(&report.findings).unwrap_or_default())
        };

        let skill_id = SkillRepository::new_skill_id();
        let file_path = skill_dir.join("SKILL.md").to_string_lossy().into_owned();

        let insert_row = InsertSkillRow {
            id: skill_id.clone(),
            name: parsed.name.clone(),
            version: parsed.version.clone(),
            description: parsed.description.clone(),
            source_type: input.source_type,
            file_path,
            metadata_json,
            validation_status: SkillValidationStatus::Valid,
            validation_errors_json,
            approval_status: SkillApprovalStatus::Pending,
            enabled: false,
        };

        let idem_pair = idempotency_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(|k| (k, req_hash.as_str()));

        let mut approval_id: Option<String> = None;

        let db_res: Result<()> = async {
            let mut tx = self.db.begin_write().await?;
            self.repo
                .insert_in_tx(&mut tx, &insert_row, idem_pair)
                .await?;

            let mut pending_proposed_evt: Option<EventEnvelope> = None;
            // Self-learned (`M1`) or task-originated high-risk skill proposals create an `I3`
            // approval request + notification + `skill.proposed` event atomically.
            if input.source_type == SkillSourceType::SelfLearned || input.task_id.is_some() {
                if let Some(ref task_id) = input.task_id {
                    let apr_id = format!("apr_{}", new_id());
                    let risk_str = match report.highest_risk_tier {
                        RiskTier::High | RiskTier::Prohibited => "high",
                        _ => "medium",
                    };
                    let action_hash = ApprovalService::compute_action_hash(
                        "skill_activation",
                        &parsed.name,
                        &serde_json::json!({
                            "skill_id": skill_id,
                            "version": parsed.version,
                        }),
                    );
                    let summary = format!(
                        "Activate {} skill '{}' (v{})",
                        input.source_type, parsed.name, parsed.version
                    );
                    let payload = serde_json::json!({
                        "skill_id": skill_id,
                        "skill_name": parsed.name,
                        "source_type": input.source_type.as_str(),
                        "version": parsed.version,
                        "required_tools": parsed.required_tools,
                        "requested_permissions": parsed.requested_permissions,
                        "action_hash": action_hash,
                        "auto_enable": true,
                    });
                    sqlx::query(
                        r#"
                        INSERT INTO approvals (
                            id, task_id, tool_execution_id, action_type, risk_tier, summary,
                            payload_redacted_json, status, created_at
                        ) VALUES (?, ?, NULL, 'skill_activation', ?, ?, ?, 'pending', ?)
                        "#,
                    )
                    .bind(&apr_id)
                    .bind(task_id)
                    .bind(risk_str)
                    .bind(&summary)
                    .bind(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string()))
                    .bind(now_utc_iso())
                    .execute(&mut *tx)
                    .await?;

                    sqlx::query(
                        r#"
                        INSERT INTO notifications (id, category, severity, title, body, target_ref, created_at)
                        VALUES (?, 'approval', 'warning', ?, ?, ?, ?)
                        "#,
                    )
                    .bind(format!("ntf_{}", new_id()))
                    .bind(format!("Skill approval requested: {}", parsed.name))
                    .bind(&summary)
                    .bind(&apr_id)
                    .bind(now_utc_iso())
                    .execute(&mut *tx)
                    .await?;

                    approval_id = Some(apr_id);
                }

                let proposed_evt = EventEnvelope::new(
                    "skill.proposed",
                    "agent-runtime",
                    SourceDomain::Agent,
                    skill_id.clone(),
                    correlation_id.to_string(),
                    None,
                    serde_json::json!({
                        "skill_id": skill_id,
                        "name": parsed.name,
                        "source_type": input.source_type.as_str(),
                        "approval_id": approval_id,
                        "requires_approval": true,
                    }),
                );
                insert_outbox_event(&mut tx, &proposed_evt).await?;
                pending_proposed_evt = Some(proposed_evt);
            }

            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: actor_type.to_string(),
                        actor_id: actor_id.map(str::to_string),
                        action: "skill_installed".to_string(),
                        target_resource: format!("skill:{}", parsed.name),
                        outcome: "allow".to_string(),
                        metadata: serde_json::json!({
                            "skill_id": skill_id,
                            "source_type": input.source_type.as_str(),
                            "version": parsed.version,
                            "requires_approval": report.requires_approval,
                            "enabled": false,
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;

            tx.commit().await?;
            if let Some(evt) = pending_proposed_evt {
                self.events.publish(evt);
            }
            Ok(())
        }
        .await;

        if let Err(err) = db_res {
            let _ = std::fs::remove_dir_all(&skill_dir);
            return Err(err);
        }

        let skill = self
            .repo
            .get_by_id(&skill_id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("inserted skill disappeared".into()))?;

        Ok(InstallSkillOutcome {
            skill,
            report,
            approval_id,
            created: true,
        })
    }

    /// Install a trusted built-in skill shipped with Craftoria (`source_type = 'builtin'`).
    pub async fn install_builtin_skill(
        &self,
        content_markdown: &str,
        resources: Vec<SkillResourceFileInput>,
        enabled: bool,
        correlation_id: &str,
    ) -> Result<SkillRecord> {
        validate_resource_inputs(&resources)?;
        let (parsed_opt, report) = self
            .validator
            .validate_markdown(content_markdown, None)
            .await?;
        let parsed = match parsed_opt {
            Some(doc) if report.valid => doc,
            _ => {
                return Err(validation_report_error(
                    "SKILL_VALIDATION_FAILED",
                    "builtin SKILL.md failed C6 validation",
                    &report,
                ));
            }
        };

        if let Some(existing) = self.repo.get_by_name(&parsed.name).await? {
            return Ok(existing);
        }

        let skill_dir = self.managed_dir_for(SkillSourceType::Builtin, &parsed.name)?;
        write_skill_dir_atomic(&skill_dir, content_markdown, &resources)?;
        let scanned_resources = scan_skill_resources(&skill_dir)?;
        let metadata_json = build_metadata_json(&parsed, &report, &scanned_resources);

        let skill_id = SkillRepository::new_skill_id();
        let insert_row = InsertSkillRow {
            id: skill_id.clone(),
            name: parsed.name.clone(),
            version: parsed.version,
            description: parsed.description,
            source_type: SkillSourceType::Builtin,
            file_path: skill_dir.join("SKILL.md").to_string_lossy().into_owned(),
            metadata_json,
            validation_status: SkillValidationStatus::Valid,
            validation_errors_json: None,
            approval_status: SkillApprovalStatus::Approved,
            enabled,
        };

        let mut tx = self.db.begin_write().await?;
        self.repo.insert_in_tx(&mut tx, &insert_row, None).await?;
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "system".to_string(),
                    actor_id: None,
                    action: "builtin_skill_registered".to_string(),
                    target_resource: format!("skill:{}", parsed.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "skill_id": skill_id, "enabled": enabled }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.repo
            .get_by_id(&skill_id)
            .await?
            .ok_or_else(|| CraftoriaError::Internal("builtin skill missing after insert".into()))
    }

    /// Convenience helper for `M1` Self-Learning Skills proposing a draft workflow skill.
    pub async fn propose_self_learned_skill(
        &self,
        agent_id: &str,
        task_id: &str,
        content_markdown: &str,
        resources: Vec<SkillResourceFileInput>,
        correlation_id: &str,
    ) -> Result<InstallSkillOutcome> {
        self.install_skill(
            "agent",
            Some(agent_id),
            InstallSkillInput {
                name: None,
                source_type: SkillSourceType::SelfLearned,
                content_markdown: content_markdown.to_string(),
                resources,
                task_id: Some(task_id.to_string()),
            },
            None,
            correlation_id,
        )
        .await
    }

    /// Update a skill's `SKILL.md` content, approval status, or enabled flag (`C5`).
    /// Updating invalid `content_markdown` preserves the prior working version (`SECURITY-ARCHITECTURE` §18).
    pub async fn update_skill(
        &self,
        actor_id: &str,
        id_or_name: &str,
        input: UpdateSkillInput,
        correlation_id: &str,
    ) -> Result<SkillRecord> {
        let existing = self
            .repo
            .get_by_id_or_name(id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{id_or_name}' does not exist"),
                )
            })?;

        if input.content_markdown.is_some() && existing.source_type == SkillSourceType::Builtin {
            return Err(CraftoriaError::conflict(
                "CANNOT_MODIFY_BUILTIN",
                "built-in skills cannot be modified",
            ));
        }

        let skill_dir = Path::new(&existing.file_path)
            .parent()
            .ok_or_else(|| CraftoriaError::Internal("invalid skill file_path".into()))?;

        let mut next_approval = input.approval_status.unwrap_or(existing.approval_status);
        let mut next_enabled = input.enabled.unwrap_or(existing.enabled);
        let mut requires_approval = existing
            .metadata_json
            .get("requires_approval")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut validation_status = existing.validation_status;

        if let Some(ref new_markdown) = input.content_markdown {
            let (parsed_opt, report) = self
                .validator
                .validate_markdown(new_markdown, Some(skill_dir))
                .await?;

            let parsed = match parsed_opt {
                Some(doc) if report.valid => doc,
                _ => {
                    // Preserve prior valid version on disk and in SQLite (`C5` / §18).
                    let _ = self
                        .audit
                        .record(AuditEntry {
                            actor_type: "user".to_string(),
                            actor_id: Some(actor_id.to_string()),
                            action: "skill_update_rejected".to_string(),
                            target_resource: format!("skill:{}", existing.name),
                            outcome: "deny".to_string(),
                            metadata: serde_json::json!({
                                "skill_id": existing.id,
                                "findings": report.findings,
                            }),
                            correlation_id: Some(correlation_id.to_string()),
                        })
                        .await;
                    return Err(validation_report_error(
                        "SKILL_VALIDATION_FAILED",
                        "updated SKILL.md failed C6 validation; previous valid version preserved",
                        &report,
                    ));
                }
            };

            if parsed.name != existing.name {
                return Err(CraftoriaError::validation_field(
                    "SKILL_NAME_IMMUTABLE",
                    "name",
                    format!(
                        "updated SKILL.md name '{}' must match existing skill name '{}'",
                        parsed.name, existing.name
                    ),
                    "Skill name cannot be changed during update.",
                ));
            }

            let permissions_elevated =
                detect_permission_elevation(&existing.metadata_json, &parsed);
            requires_approval = report.requires_approval;
            validation_status = SkillValidationStatus::Valid;

            if permissions_elevated {
                next_approval = if input.approval_status == Some(SkillApprovalStatus::Approved)
                    || (input.confirm_permissions
                        && existing.source_type != SkillSourceType::SelfLearned)
                {
                    SkillApprovalStatus::Approved
                } else {
                    SkillApprovalStatus::Pending
                };
                if next_approval != SkillApprovalStatus::Approved {
                    next_enabled = false;
                }
            }

            // Backup prior SKILL.md before atomic overwrite so DB failure restores prior file cleanly.
            let prev_content = tokio::fs::read(&existing.file_path).await.ok();
            write_skill_dir_atomic(skill_dir, new_markdown, &[])?;

            let scanned_resources = scan_skill_resources(skill_dir)?;
            let new_meta = build_metadata_json(&parsed, &report, &scanned_resources);
            let new_errs = if report.findings.is_empty() {
                None
            } else {
                Some(serde_json::to_value(&report.findings).unwrap_or_default())
            };

            // Enforce approval gate if caller simultaneously requested `enabled: true`.
            if next_enabled {
                self.enforce_enable_gates(
                    &existing.name,
                    existing.source_type,
                    validation_status,
                    next_approval,
                    requires_approval,
                    input.confirm_permissions,
                    input.approval_status,
                )?;
                next_approval = SkillApprovalStatus::Approved;
            }

            let mut tx = self.db.begin_write().await?;
            let db_res = async {
                self.repo
                    .update_content_in_tx(
                        &mut tx,
                        &existing.id,
                        &parsed.version,
                        &parsed.description,
                        &new_meta,
                        validation_status,
                        new_errs.as_ref(),
                        next_approval,
                        next_enabled,
                    )
                    .await?;

                self.audit
                    .record_in_tx(
                        &mut tx,
                        AuditEntry {
                            actor_type: "user".to_string(),
                            actor_id: Some(actor_id.to_string()),
                            action: if permissions_elevated {
                                "skill_permissions_elevated".to_string()
                            } else {
                                "skill_updated".to_string()
                            },
                            target_resource: format!("skill:{}", existing.name),
                            outcome: "allow".to_string(),
                            metadata: serde_json::json!({
                                "skill_id": existing.id,
                                "version": parsed.version,
                                "permissions_elevated": permissions_elevated,
                                "enabled": next_enabled,
                                "approval_status": next_approval.as_str(),
                            }),
                            correlation_id: Some(correlation_id.to_string()),
                        },
                    )
                    .await?;
                tx.commit().await
            }
            .await;

            if let Err(e) = db_res {
                if let Some(prev) = prev_content {
                    let _ = tokio::fs::write(&existing.file_path, prev).await;
                }
                return Err(e);
            }

            if !next_enabled {
                self.loader.evict_skill_globally(&existing.id).await;
            }
        } else {
            // Activation / approval toggle without changing markdown content.
            if next_enabled {
                // Re-verify SKILL.md on disk before allowing activation (`C2`/`C6`).
                if !Path::new(&existing.file_path).exists() {
                    let _ = self
                        .revalidate_skill(actor_id, &existing.id, correlation_id)
                        .await;
                    return Err(CraftoriaError::validation(
                        "SKILL_NOT_VALIDATED",
                        format!("SKILL.md for '{}' is missing on disk", existing.name),
                    ));
                }
                self.enforce_enable_gates(
                    &existing.name,
                    existing.source_type,
                    validation_status,
                    next_approval,
                    requires_approval,
                    input.confirm_permissions,
                    input.approval_status,
                )?;
                next_approval = SkillApprovalStatus::Approved;
            } else if input.approval_status == Some(SkillApprovalStatus::Rejected) {
                next_enabled = false;
            }

            let mut tx = self.db.begin_write().await?;
            self.repo
                .update_activation_in_tx(&mut tx, &existing.id, next_approval, next_enabled)
                .await?;
            self.audit
                .record_in_tx(
                    &mut tx,
                    AuditEntry {
                        actor_type: "user".to_string(),
                        actor_id: Some(actor_id.to_string()),
                        action: if next_enabled {
                            "skill_enabled".to_string()
                        } else {
                            "skill_disabled".to_string()
                        },
                        target_resource: format!("skill:{}", existing.name),
                        outcome: "allow".to_string(),
                        metadata: serde_json::json!({
                            "skill_id": existing.id,
                            "enabled": next_enabled,
                            "approval_status": next_approval.as_str(),
                        }),
                        correlation_id: Some(correlation_id.to_string()),
                    },
                )
                .await?;
            tx.commit().await?;

            if !next_enabled {
                self.loader.evict_skill_globally(&existing.id).await;
            }
        }

        self.repo
            .get_by_id(&existing.id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("SKILL_NOT_FOUND", "skill disappeared"))
    }

    #[allow(clippy::too_many_arguments)]
    fn enforce_enable_gates(
        &self,
        name: &str,
        source_type: SkillSourceType,
        validation_status: SkillValidationStatus,
        approval_status: SkillApprovalStatus,
        requires_approval: bool,
        confirm_permissions: bool,
        explicit_approval_update: Option<SkillApprovalStatus>,
    ) -> Result<()> {
        if validation_status != SkillValidationStatus::Valid {
            return Err(CraftoriaError::validation(
                "SKILL_NOT_VALIDATED",
                format!("cannot enable skill '{name}' because validation_status is not valid"),
            ));
        }
        if approval_status == SkillApprovalStatus::Rejected {
            return Err(CraftoriaError::validation(
                "SKILL_REJECTED",
                format!("cannot enable rejected skill '{name}'"),
            ));
        }
        if source_type == SkillSourceType::SelfLearned
            && approval_status != SkillApprovalStatus::Approved
        {
            return Err(CraftoriaError::validation(
                "SKILL_NOT_APPROVED",
                format!(
                    "self-learned skill '{name}' requires explicit I3 approval before enabling"
                ),
            ));
        }
        if requires_approval
            && approval_status != SkillApprovalStatus::Approved
            && !confirm_permissions
            && explicit_approval_update != Some(SkillApprovalStatus::Approved)
        {
            return Err(CraftoriaError::validation(
                "SKILL_APPROVAL_REQUIRED",
                format!(
                    "skill '{name}' requests high-risk permissions and requires explicit confirmation (confirm_permissions=true or approval)"
                ),
            ));
        }
        Ok(())
    }

    /// Re-run `C6` structural, dependency, and permission validation on an existing skill.
    pub async fn revalidate_skill(
        &self,
        actor_id: &str,
        id_or_name: &str,
        correlation_id: &str,
    ) -> Result<(SkillRecord, SkillValidationReport)> {
        let existing = self
            .repo
            .get_by_id_or_name(id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{id_or_name}' does not exist"),
                )
            })?;

        let file_path = Path::new(&existing.file_path);
        let skill_dir = file_path.parent();

        let (parsed_opt, report) = match tokio::fs::read_to_string(file_path).await {
            Ok(raw) => self.validator.validate_markdown(&raw, skill_dir).await?,
            Err(err) => {
                let finding = ValidationFinding {
                    code: "SKILL_FILE_MISSING".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("file_path".to_string()),
                    line: None,
                    message: format!("SKILL.md unreadable on disk: {err}"),
                };
                let report = SkillValidationReport {
                    valid: false,
                    validation_status: SkillValidationStatus::Invalid,
                    requires_approval: false,
                    highest_risk_tier: RiskTier::Low,
                    findings: vec![finding.clone()],
                    errors: vec![finding],
                    warnings: Vec::new(),
                    missing_tools: Vec::new(),
                    prohibited_tools: Vec::new(),
                    high_risk_tools: Vec::new(),
                    high_risk_permissions: Vec::new(),
                };
                (None, report)
            }
        };

        let errs_val = if report.findings.is_empty() {
            None
        } else {
            Some(serde_json::to_value(&report.findings).unwrap_or_default())
        };

        let mut tx = self.db.begin_write().await?;
        if let Some(parsed) = parsed_opt
            && report.valid
        {
            let resources = match skill_dir {
                Some(d) => scan_skill_resources(d).unwrap_or_default(),
                None => Vec::new(),
            };
            let new_meta = build_metadata_json(&parsed, &report, &resources);
            let elevated = detect_permission_elevation(&existing.metadata_json, &parsed);
            let next_approval = if elevated {
                SkillApprovalStatus::Pending
            } else {
                existing.approval_status
            };
            let keep_enabled =
                !elevated && existing.enabled && next_approval == SkillApprovalStatus::Approved;
            self.repo
                .update_content_in_tx(
                    &mut tx,
                    &existing.id,
                    &parsed.version,
                    &parsed.description,
                    &new_meta,
                    SkillValidationStatus::Valid,
                    errs_val.as_ref(),
                    next_approval,
                    keep_enabled,
                )
                .await?;
            // Always evict cached instructions so revalidated on-disk edits take effect immediately.
            self.loader.evict_skill_globally(&existing.id).await;
        } else {
            self.repo
                .update_validation_in_tx(
                    &mut tx,
                    &existing.id,
                    SkillValidationStatus::Invalid,
                    errs_val.as_ref(),
                    true,
                )
                .await?;
            self.loader.evict_skill_globally(&existing.id).await;
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "skill_validated".to_string(),
                    target_resource: format!("skill:{}", existing.name),
                    outcome: if report.valid { "allow" } else { "deny" }.to_string(),
                    metadata: serde_json::json!({
                        "skill_id": existing.id,
                        "validation_status": report.validation_status.as_str(),
                        "error_count": report.errors.len(),
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        tx.commit().await?;

        let updated = self
            .repo
            .get_by_id(&existing.id)
            .await?
            .ok_or_else(|| CraftoriaError::not_found("SKILL_NOT_FOUND", "skill disappeared"))?;

        Ok((updated, report))
    }

    /// Delete a non-builtin skill from SQLite and managed filesystem storage (`C5`).
    pub async fn delete_skill(
        &self,
        actor_id: &str,
        id_or_name: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let existing = self
            .repo
            .get_by_id_or_name(id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{id_or_name}' does not exist"),
                )
            })?;

        if existing.source_type == SkillSourceType::Builtin {
            return Err(CraftoriaError::conflict(
                "CANNOT_DELETE_BUILTIN",
                format!("built-in skill '{}' cannot be deleted", existing.name),
            ));
        }

        let mut tx = self.db.begin_write().await?;
        let deleted = self.repo.delete_in_tx(&mut tx, &existing.id).await?;
        if !deleted {
            return Err(CraftoriaError::not_found(
                "SKILL_NOT_FOUND",
                format!("skill '{id_or_name}' does not exist"),
            ));
        }
        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "skill_deleted".to_string(),
                    target_resource: format!("skill:{}", existing.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "skill_id": existing.id }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        self.loader.evict_skill_globally(&existing.id).await;

        // Remove managed directory only if safely contained inside `skills_root`.
        if let Some(dir) = Path::new(&existing.file_path).parent()
            && dir.exists()
            && self.skills_root.exists()
            && let (Ok(canon_root), Ok(canon_dir)) = (
                std::fs::canonicalize(&self.skills_root),
                std::fs::canonicalize(dir),
            )
            && canon_dir.starts_with(&canon_root)
            && canon_dir != canon_root
        {
            let _ = std::fs::remove_dir_all(&canon_dir);
        }

        Ok(())
    }

    pub async fn get_skill_details(&self, id_or_name: &str) -> Result<SkillDetails> {
        let skill = self
            .repo
            .get_by_id_or_name(id_or_name)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "SKILL_NOT_FOUND",
                    format!("skill '{id_or_name}' does not exist"),
                )
            })?;

        let content_markdown = tokio::fs::read_to_string(&skill.file_path)
            .await
            .ok()
            .map(|raw| self.redactor.redact_str(&raw));
        let resources = Path::new(&skill.file_path)
            .parent()
            .and_then(|d| scan_skill_resources(d).ok())
            .unwrap_or_default();

        Ok(SkillDetails {
            skill,
            content_markdown,
            resources,
        })
    }

    pub async fn list_and_search(
        &self,
        query: SkillDiscoveryQuery,
    ) -> Result<Vec<SkillDiscoveryHit>> {
        self.discovery.search(query).await
    }

    pub async fn discover_for_agent(
        &self,
        agent_id: &str,
        q: Option<&str>,
        category: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SkillDiscoveryHit>> {
        self.discovery
            .discover_for_agent(agent_id, q, category, tag, limit)
            .await
    }

    pub async fn tier1_summaries_for_agent(
        &self,
        agent_id: &str,
    ) -> Result<Vec<SkillTier1Summary>> {
        self.loader.tier1_summaries_for_agent(agent_id).await
    }

    pub async fn load_skill(
        &self,
        scope: &SkillLoadScope,
        agent_id: &str,
        skill_id_or_name: &str,
        correlation_id: &str,
    ) -> Result<SkillTier2Payload> {
        self.loader
            .load_skill(scope, agent_id, skill_id_or_name, correlation_id)
            .await
    }

    pub async fn unload_skill(
        &self,
        scope: &SkillLoadScope,
        skill_id_or_name: &str,
        correlation_id: &str,
    ) -> Result<bool> {
        self.loader
            .unload_skill(scope, skill_id_or_name, correlation_id)
            .await
    }

    pub async fn read_skill_resource(
        &self,
        agent_id: &str,
        skill_id_or_name: &str,
        relative_path: &str,
        max_bytes: Option<usize>,
        correlation_id: &str,
    ) -> Result<SkillTier3Resource> {
        self.loader
            .read_skill_resource(
                agent_id,
                skill_id_or_name,
                relative_path,
                max_bytes,
                correlation_id,
            )
            .await
    }

    /// Install from an external `SKILL.md` file or skill directory path on disk (`C5` CLI/import).
    pub async fn install_from_path(
        &self,
        actor_id: &str,
        source_path: &Path,
        source_type: SkillSourceType,
        correlation_id: &str,
    ) -> Result<InstallSkillOutcome> {
        let canonical_src = std::fs::canonicalize(source_path).map_err(|e| {
            CraftoriaError::not_found(
                "SKILL_SOURCE_NOT_FOUND",
                format!(
                    "skill source '{}' cannot be accessed: {e}",
                    source_path.display()
                ),
            )
        })?;

        let (skill_dir, skill_md_path) = if canonical_src.is_dir() {
            let md = resolve_in_skill_dir(&canonical_src, "SKILL.md", false)?;
            (canonical_src.clone(), md)
        } else {
            let file_name = canonical_src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if file_name != "SKILL.md" {
                return Err(CraftoriaError::validation(
                    "INVALID_SKILL_FILENAME",
                    "skill definition file must be named 'SKILL.md'",
                ));
            }
            let dir = canonical_src
                .parent()
                .ok_or_else(|| CraftoriaError::Internal("invalid SKILL.md parent".into()))?
                .to_path_buf();
            (dir, canonical_src)
        };

        let meta = tokio::fs::metadata(&skill_md_path).await.map_err(|e| {
            CraftoriaError::not_found("SKILL_FILE_MISSING", format!("cannot stat SKILL.md: {e}"))
        })?;
        if meta.len() as usize > self.max_skill_file_bytes {
            return Err(CraftoriaError::validation(
                "SKILL_FILE_TOO_LARGE",
                format!("SKILL.md exceeds {} byte limit", self.max_skill_file_bytes),
            ));
        }

        let content_markdown = tokio::fs::read_to_string(&skill_md_path)
            .await
            .map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_SKILL_ENCODING",
                    format!("SKILL.md must be valid UTF-8: {e}"),
                )
            })?;

        let scanned = scan_skill_resources(&skill_dir)?;
        let mut resources = Vec::with_capacity(scanned.len());
        for entry in scanned {
            let safe_res = resolve_in_skill_dir(&skill_dir, &entry.relative_path, false)?;
            let res_content = tokio::fs::read_to_string(&safe_res).await.map_err(|e| {
                CraftoriaError::validation(
                    "INVALID_SKILL_RESOURCE",
                    format!(
                        "resource '{}' must be readable UTF-8: {e}",
                        entry.relative_path
                    ),
                )
            })?;
            resources.push(SkillResourceFileInput {
                relative_path: entry.relative_path,
                content: res_content,
            });
        }

        // Also validate parse upfront before delegating to install_skill.
        let _ = parse_skill_markdown(&content_markdown, self.max_skill_file_bytes)
            .map_err(|f| f.into_error())?;

        self.install_skill(
            "user",
            Some(actor_id),
            InstallSkillInput {
                name: None,
                source_type,
                content_markdown,
                resources,
                task_id: None,
            },
            None,
            correlation_id,
        )
        .await
    }

    fn managed_dir_for(&self, source_type: SkillSourceType, name: &str) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.skills_root).map_err(|e| {
            CraftoriaError::Internal(format!(
                "failed to create skills root '{}': {e}",
                self.skills_root.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.skills_root, std::fs::Permissions::from_mode(0o700));
        }

        let rel = format!("{}/{}", source_type.as_str(), name);
        resolve_in_skill_dir(&self.skills_root, &rel, true)
    }
}

fn validate_resource_inputs(resources: &[SkillResourceFileInput]) -> Result<()> {
    for res in resources {
        let normalized = res.relative_path.replace('\\', "/");
        if normalized == "SKILL.md" || normalized.starts_with('/') || normalized.contains("..") {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("invalid skill resource path '{}'", res.relative_path),
            ));
        }
        let allowed_prefix = normalized.starts_with("references/")
            || normalized.starts_with("scripts/")
            || normalized.starts_with("assets/");
        if !allowed_prefix {
            return Err(CraftoriaError::validation(
                "INVALID_SKILL_RESOURCE_PATH",
                format!(
                    "skill resource '{}' must reside under references/, scripts/, or assets/",
                    res.relative_path
                ),
            ));
        }
    }
    Ok(())
}

fn write_skill_dir_atomic(
    skill_dir: &Path,
    content_markdown: &str,
    resources: &[SkillResourceFileInput],
) -> Result<()> {
    std::fs::create_dir_all(skill_dir).map_err(|e| {
        CraftoriaError::Internal(format!(
            "failed to create skill directory '{}': {e}",
            skill_dir.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(skill_dir, std::fs::Permissions::from_mode(0o700));
    }

    let skill_md_path = resolve_in_skill_dir(skill_dir, "SKILL.md", true)?;
    atomic_write_file(&skill_md_path, content_markdown.as_bytes())?;

    for res in resources {
        let safe_path = resolve_in_skill_dir(skill_dir, &res.relative_path, true)?;
        if let Some(parent) = safe_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| CraftoriaError::Internal(format!("create resource dir: {e}")))?;
        }
        atomic_write_file(&safe_path, res.content.as_bytes())?;
    }

    Ok(())
}

fn atomic_write_file(target: &Path, bytes: &[u8]) -> Result<()> {
    let tmp_name = format!(
        ".craftoria_skill_tmp_{}_{}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        new_id()
    );
    let tmp_path = target.with_file_name(tmp_name);
    std::fs::write(&tmp_path, bytes)
        .map_err(|e| CraftoriaError::Internal(format!("failed writing temp skill file: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp_path, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        CraftoriaError::Internal(format!("failed committing skill file: {e}"))
    })?;
    Ok(())
}

fn build_metadata_json(
    parsed: &ParsedSkillDocument,
    report: &SkillValidationReport,
    resources: &[crate::skills::model::SkillResourceEntry],
) -> serde_json::Value {
    serde_json::json!({
        "category": parsed.category,
        "tags": parsed.tags,
        "triggers": parsed.triggers,
        "dependencies": parsed.dependencies,
        "required_tools": parsed.required_tools,
        "requested_permissions": parsed.requested_permissions,
        "resources": resources,
        "requires_approval": report.requires_approval,
        "highest_risk_tier": report.highest_risk_tier.as_str(),
    })
}

fn detect_permission_elevation(
    old_meta: &serde_json::Value,
    new_doc: &ParsedSkillDocument,
) -> bool {
    let old_tools: Vec<String> = old_meta
        .get("required_tools")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    if new_doc
        .required_tools
        .iter()
        .any(|t| !old_tools.contains(t))
    {
        return true;
    }

    let old_perms = old_meta.get("requested_permissions");
    let old_net = old_perms
        .and_then(|p| p.get("network"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if new_doc.requested_permissions.network && !old_net {
        return true;
    }

    let old_elevated = old_perms
        .and_then(|p| p.get("elevated"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if new_doc.requested_permissions.elevated && !old_elevated {
        return true;
    }

    let old_fs = old_perms
        .and_then(|p| p.get("filesystem"))
        .and_then(|v| v.as_str());
    if let Some(ref new_fs) = new_doc.requested_permissions.filesystem
        && old_fs != Some(new_fs.as_str())
    {
        return true;
    }

    let old_scopes: Vec<String> = old_perms
        .and_then(|p| p.get("scopes"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if new_doc
        .requested_permissions
        .scopes
        .iter()
        .any(|s| !old_scopes.contains(s))
    {
        return true;
    }

    let old_perm_tools: Vec<String> = old_perms
        .and_then(|p| p.get("tools"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    new_doc
        .requested_permissions
        .tools
        .iter()
        .any(|t| !old_perm_tools.contains(t))
}

fn validation_report_error(
    code: &'static str,
    summary: &str,
    report: &SkillValidationReport,
) -> CraftoriaError {
    let detail_msgs = report
        .errors
        .iter()
        .map(|f| match f.line {
            Some(l) => format!("line {l}: {}", f.message),
            None => f.message.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    let msg = if detail_msgs.is_empty() {
        summary.to_string()
    } else {
        format!("{summary}: {detail_msgs}")
    };

    CraftoriaError::Validation {
        code,
        message: msg,
        details: serde_json::json!({
            "report": report,
            "findings": report.findings,
        }),
    }
}
