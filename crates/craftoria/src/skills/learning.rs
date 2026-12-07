use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::core::error::Result;
use crate::core::ids::now_utc_iso;
use crate::core::settings::ConfigStore;
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::skills::service::{InstallSkillOutcome, SkillService};
use crate::storage::Database;

const DEFAULT_MIN_OCCURRENCES: i64 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillPatternObservation {
    pub pattern_key: String,
    pub agent_id: String,
    pub signature_json: Value,
    pub occurrence_count: i64,
    pub last_task_id: Option<String>,
    pub proposed_skill_id: Option<String>,
    pub updated_at: String,
}

/// Detects repeated task tool-execution patterns and proposes draft `SKILL.md` candidates (`M1`).
/// Drafts are always `enabled = false` with an explicit `I3` approval + `H8` notification,
/// respect the `m1.self_learning_enabled` opt-out setting, and never elevate caller permissions.
#[derive(Clone)]
pub struct SelfLearningEngine {
    db: Database,
    skills: SkillService,
    config_store: ConfigStore,
    audit: AuditLogger,
}

impl SelfLearningEngine {
    pub fn new(
        db: Database,
        skills: SkillService,
        config_store: ConfigStore,
        audit: AuditLogger,
    ) -> Self {
        Self {
            db,
            skills,
            config_store,
            audit,
        }
    }

    pub async fn is_enabled(&self) -> Result<bool> {
        let val = self.config_store.get("m1.self_learning_enabled").await?;
        Ok(val.and_then(|v| v.as_bool()).unwrap_or(true))
    }

    pub async fn min_occurrences(&self) -> Result<i64> {
        let val = self.config_store.get("m1.min_pattern_occurrences").await?;
        Ok(val
            .and_then(|v| v.as_i64())
            .unwrap_or(DEFAULT_MIN_OCCURRENCES)
            .clamp(2, 20))
    }

    /// Observe a successfully completed task; when a repeated tool sequence reaches threshold,
    /// draft a candidate `self_learned` skill requiring explicit `I3` approval.
    pub async fn observe_completed_task(
        &self,
        task_id: &str,
        agent_id: &str,
        prompt_redacted: &str,
        correlation_id: &str,
    ) -> Result<Option<InstallSkillOutcome>> {
        if !self.is_enabled().await? {
            return Ok(None);
        }

        let tool_rows = sqlx::query(
            r#"
            SELECT t.name
            FROM tool_executions te
            JOIN tools t ON t.id = te.tool_id
            WHERE te.task_id = ? AND te.status = 'succeeded'
            ORDER BY te.created_at ASC, te.id ASC
            "#,
        )
        .bind(task_id)
        .fetch_all(self.db.read_pool())
        .await?;

        if tool_rows.is_empty() {
            return Ok(None);
        }

        let tool_sequence: Vec<String> = tool_rows.iter().map(|r| r.get("name")).collect();
        let mut unique_tools: Vec<String> = Vec::new();
        for name in &tool_sequence {
            if !unique_tools.contains(name) {
                unique_tools.push(name.clone());
            }
        }

        let pattern_key = compute_pattern_key(agent_id, &tool_sequence);
        let signature_json = serde_json::json!({
            "agent_id": agent_id,
            "tool_sequence": tool_sequence,
            "unique_tools": unique_tools,
            "sample_prompt": truncate_summary(prompt_redacted, 160),
        });
        let sig_str = serde_json::to_string(&signature_json).unwrap_or_else(|_| "{}".into());
        let now = now_utc_iso();

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO skill_pattern_observations (
                pattern_key, agent_id, signature_json, occurrence_count, last_task_id, updated_at
            ) VALUES (?, ?, ?, 1, ?, ?)
            ON CONFLICT(pattern_key) DO UPDATE SET
                signature_json = excluded.signature_json,
                occurrence_count = skill_pattern_observations.occurrence_count + 1,
                last_task_id = excluded.last_task_id,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&pattern_key)
        .bind(agent_id)
        .bind(&sig_str)
        .bind(task_id)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let obs_row = sqlx::query(
            "SELECT occurrence_count, proposed_skill_id FROM skill_pattern_observations WHERE pattern_key = ?",
        )
        .bind(&pattern_key)
        .fetch_one(&mut *tx)
        .await?;
        let count: i64 = obs_row.get("occurrence_count");
        let existing_skill: Option<String> = obs_row.get("proposed_skill_id");
        tx.commit().await?;

        if existing_skill.is_some() {
            return Ok(None);
        }

        let threshold = self.min_occurrences().await?;
        if count < threshold {
            return Ok(None);
        }

        let skill_name = format!("auto-{pattern_key}");
        if let Some(existing_id) = self
            .skills
            .list_and_search(Default::default())
            .await
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|s| s.summary.name == skill_name)
                    .map(|s| s.summary.id)
            })
        {
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                "UPDATE skill_pattern_observations SET proposed_skill_id = ? WHERE pattern_key = ?",
            )
            .bind(&existing_id)
            .bind(&pattern_key)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(None);
        }

        let candidate_md = build_candidate_skill_markdown(
            &skill_name,
            &tool_sequence,
            &unique_tools,
            prompt_redacted,
            count,
        );
        let outcome = self
            .skills
            .propose_self_learned_skill(
                agent_id,
                task_id,
                &candidate_md,
                Vec::new(),
                correlation_id,
            )
            .await?;

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE skill_pattern_observations SET proposed_skill_id = ?, updated_at = ? WHERE pattern_key = ?",
        )
        .bind(&outcome.skill.id)
        .bind(now_utc_iso())
        .bind(&pattern_key)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "agent".to_string(),
                    actor_id: Some(agent_id.to_string()),
                    action: "skill.pattern_detected".to_string(),
                    target_resource: format!("skill:{}", outcome.skill.name),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "pattern_key": pattern_key,
                        "occurrence_count": count,
                        "skill_id": outcome.skill.id,
                        "approval_id": outcome.approval_id,
                        "enabled": outcome.skill.enabled,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;
        tx.commit().await?;

        Ok(Some(outcome))
    }

    pub async fn list_observations(&self, limit: i64) -> Result<Vec<SkillPatternObservation>> {
        let rows = sqlx::query(
            r#"
            SELECT pattern_key, agent_id, signature_json, occurrence_count,
                   last_task_id, proposed_skill_id, updated_at
            FROM skill_pattern_observations
            ORDER BY updated_at DESC
            LIMIT ?
            "#,
        )
        .bind(limit.clamp(1, 200))
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let sig_raw: String = r.get("signature_json");
                SkillPatternObservation {
                    pattern_key: r.get("pattern_key"),
                    agent_id: r.get("agent_id"),
                    signature_json: serde_json::from_str(&sig_raw).unwrap_or(Value::Null),
                    occurrence_count: r.get("occurrence_count"),
                    last_task_id: r.get("last_task_id"),
                    proposed_skill_id: r.get("proposed_skill_id"),
                    updated_at: r.get("updated_at"),
                }
            })
            .collect())
    }
}

fn compute_pattern_key(agent_id: &str, tool_sequence: &[String]) -> String {
    let mut h = Sha256::new();
    h.update(agent_id.as_bytes());
    h.update(b"|");
    h.update(tool_sequence.join("->").as_bytes());
    let digest = hex::encode(h.finalize());
    digest.chars().take(12).collect()
}

fn build_candidate_skill_markdown(
    skill_name: &str,
    tool_sequence: &[String],
    unique_tools: &[String],
    prompt_redacted: &str,
    occurrence_count: i64,
) -> String {
    let tools_yaml = unique_tools
        .iter()
        .map(|t| format!("  - {t}"))
        .collect::<Vec<_>>()
        .join("\n");
    let steps_md = tool_sequence
        .iter()
        .enumerate()
        .map(|(idx, t)| format!("{}. Run `{t}`", idx + 1))
        .collect::<Vec<_>>()
        .join("\n");
    let summary = truncate_summary(prompt_redacted, 120).replace('"', "'");

    format!(
        "---\n\
         name: {skill_name}\n\
         version: \"0.1.0\"\n\
         description: \"Learned reusable workflow after {occurrence_count} runs: {summary}\"\n\
         category: workflow\n\
         tags:\n\
           - self-learned\n\
           - pattern\n\
         required_tools:\n\
         {tools_yaml}\n\
         ---\n\
         \n\
         # Learned Workflow ({skill_name})\n\
         \n\
         Detected across {occurrence_count} successful task executions.\n\
         \n\
         ## Procedure\n\
         {steps_md}\n"
    )
}

fn truncate_summary(input: &str, max_chars: usize) -> String {
    let one_line: String = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max_chars {
        one_line
    } else {
        let mut s: String = one_line.chars().take(max_chars.saturating_sub(3)).collect();
        s.push_str("...");
        s
    }
}
