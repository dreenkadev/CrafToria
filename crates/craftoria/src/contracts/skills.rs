use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::Result;
use crate::storage::Database;

/// Compact skill metadata exposed for Progressive Disclosure (`C3`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillSummary {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// Full skill instructions loaded dynamically (`C2`) for `A4` context assembly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedSkill {
    pub id: String,
    pub name: String,
    pub instructions: String,
}

#[async_trait]
pub trait SkillPort: Send + Sync {
    async fn list_skill_summaries(&self, agent_id: &str) -> Result<Vec<SkillSummary>>;
    async fn load_relevant_skills(
        &self,
        agent_id: &str,
        prompt: &str,
        max_skills: usize,
    ) -> Result<Vec<LoadedSkill>>;

    /// Context-aware dynamic loading (`C2`/`C3`) scoped to active `session_id` / `task_id`.
    async fn load_relevant_skills_for_context(
        &self,
        agent_id: &str,
        _session_id: Option<&str>,
        _task_id: Option<&str>,
        prompt: &str,
        max_skills: usize,
    ) -> Result<Vec<LoadedSkill>> {
        self.load_relevant_skills(agent_id, prompt, max_skills)
            .await
    }

    /// Unload transient task-scoped loaded skills when task execution ends (`FR-C2-003`).
    async fn unload_task_skills(&self, _task_id: &str) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Default, Clone)]
pub struct NoopSkillPort;

#[async_trait]
impl SkillPort for NoopSkillPort {
    async fn list_skill_summaries(&self, _agent_id: &str) -> Result<Vec<SkillSummary>> {
        Ok(Vec::new())
    }

    async fn load_relevant_skills(
        &self,
        _agent_id: &str,
        _prompt: &str,
        _max_skills: usize,
    ) -> Result<Vec<LoadedSkill>> {
        Ok(Vec::new())
    }
}

/// Read-only adapter querying validated & enabled skills from `skills` table (`C2`/`C3`/`C6`).
#[derive(Clone)]
pub struct SqliteSkillPort {
    db: Database,
}

impl SqliteSkillPort {
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl SkillPort for SqliteSkillPort {
    async fn list_skill_summaries(&self, _agent_id: &str) -> Result<Vec<SkillSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, description
            FROM skills
            WHERE enabled = 1 AND validation_status = 'valid' AND approval_status = 'approved'
            ORDER BY name ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| SkillSummary {
                id: r.get("id"),
                name: r.get("name"),
                description: r.get("description"),
            })
            .collect())
    }

    async fn load_relevant_skills(
        &self,
        _agent_id: &str,
        prompt: &str,
        max_skills: usize,
    ) -> Result<Vec<LoadedSkill>> {
        if max_skills == 0 {
            return Ok(Vec::new());
        }

        let rows = sqlx::query(
            r#"
            SELECT id, name, description, file_path, metadata_json
            FROM skills
            WHERE enabled = 1 AND validation_status = 'valid' AND approval_status = 'approved'
            ORDER BY name ASC
            "#,
        )
        .fetch_all(self.db.read_pool())
        .await?;

        let prompt_lower = prompt.to_lowercase();
        let mut loaded = Vec::new();
        for row in rows {
            if loaded.len() >= max_skills {
                break;
            }
            let name: String = row.get("name");
            let description: String = row.get("description");
            let file_path: String = row.get("file_path");

            let matched = prompt_lower.contains(&name.to_lowercase())
                || description
                    .split_whitespace()
                    .any(|w| w.len() >= 4 && prompt_lower.contains(&w.to_lowercase()));
            if !matched {
                continue;
            }

            if let Ok(content) = tokio::fs::read_to_string(&file_path).await {
                loaded.push(LoadedSkill {
                    id: row.get("id"),
                    name,
                    instructions: content,
                });
            }
        }

        Ok(loaded)
    }
}
