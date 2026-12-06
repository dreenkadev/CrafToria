use chrono::Datelike;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::Result;
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::storage::{Database, insert_outbox_event};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordUsageInput {
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub provider_id: String,
    pub model_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub is_estimated: bool,
    pub correlation_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TaskUsageRollup {
    pub task_id: String,
    pub direct_input_tokens: i64,
    pub direct_output_tokens: i64,
    pub direct_cost_micro_usd: i64,
    pub subagent_input_tokens: i64,
    pub subagent_output_tokens: i64,
    pub subagent_cost_micro_usd: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cost_micro_usd: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub id: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub estimated_cost_micro_usd: i64,
    pub is_estimated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetActionOnExceed {
    Pause,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetCheckOutcome {
    WithinBudget,
    Exceeded {
        budget_id: String,
        scope_type: String,
        period: String,
        action_on_exceed: BudgetActionOnExceed,
        reason: String,
    },
}

/// Persists token consumption & micro-USD cost estimates (`K5`).
#[derive(Clone)]
pub struct UsageTracker {
    db: Database,
    events: EventBus,
}

impl UsageTracker {
    pub fn new(db: Database, events: EventBus) -> Self {
        Self { db, events }
    }

    pub async fn record_usage(&self, input: RecordUsageInput) -> Result<UsageSummary> {
        let pricing: Option<(i64, i64)> = sqlx::query_as(
            "SELECT input_cost_micro_usd_per_1k, output_cost_micro_usd_per_1k FROM models WHERE id = ?",
        )
        .bind(&input.model_id)
        .fetch_optional(self.db.read_pool())
        .await?;

        let (in_rate, out_rate) = pricing.unwrap_or((0, 0));
        let in_tokens = input.input_tokens as i64;
        let out_tokens = input.output_tokens as i64;
        let cost_micro_usd = ((input.input_tokens as i128 * in_rate as i128)
            + (input.output_tokens as i128 * out_rate as i128))
            / 1000;
        let cost_micro_usd = cost_micro_usd.max(0) as i64;

        let id = format!("usg_{}", new_id());
        let now = now_utc_iso();
        let is_est = if input.is_estimated { 1i64 } else { 0i64 };

        let envelope = EventEnvelope::new(
            "usage.recorded",
            "observability",
            SourceDomain::Agent,
            input
                .task_id
                .clone()
                .unwrap_or_else(|| input.model_id.clone()),
            input.correlation_id.clone(),
            None,
            serde_json::json!({
                "usage_id": id,
                "task_id": input.task_id,
                "session_id": input.session_id,
                "agent_id": input.agent_id,
                "provider_id": input.provider_id,
                "model_id": input.model_id,
                "input_tokens": in_tokens,
                "output_tokens": out_tokens,
                "estimated_cost_micro_usd": cost_micro_usd,
                "is_estimated": input.is_estimated
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO usage_records (
                id, task_id, session_id, agent_id, provider_id, model_id,
                input_tokens, output_tokens, estimated_cost_micro_usd, is_estimated, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&input.task_id)
        .bind(&input.session_id)
        .bind(&input.agent_id)
        .bind(&input.provider_id)
        .bind(&input.model_id)
        .bind(in_tokens)
        .bind(out_tokens)
        .bind(cost_micro_usd)
        .bind(is_est)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        insert_outbox_event(&mut tx, &envelope).await?;
        tx.commit().await?;

        self.events.publish(envelope);

        Ok(UsageSummary {
            id,
            input_tokens: in_tokens,
            output_tokens: out_tokens,
            estimated_cost_micro_usd: cost_micro_usd,
            is_estimated: input.is_estimated,
        })
    }

    /// Roll up token and cost usage (`K5`, `FR-E9-003`) across a parent task and all descendant subagent tasks.
    pub async fn get_task_usage_rollup(&self, task_id: &str) -> Result<TaskUsageRollup> {
        let (direct_in, direct_out, direct_cost): (i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT COALESCE(SUM(input_tokens), 0),
                   COALESCE(SUM(output_tokens), 0),
                   COALESCE(SUM(estimated_cost_micro_usd), 0)
            FROM usage_records
            WHERE task_id = ?
            "#,
        )
        .bind(task_id)
        .fetch_one(self.db.read_pool())
        .await?;

        let (total_in, total_out, total_cost): (i64, i64, i64) = sqlx::query_as(
            r#"
            WITH RECURSIVE task_tree(id) AS (
                SELECT ?
                UNION ALL
                SELECT t.id
                FROM tasks t
                INNER JOIN task_tree tt ON t.parent_task_id = tt.id
            )
            SELECT COALESCE(SUM(u.input_tokens), 0),
                   COALESCE(SUM(u.output_tokens), 0),
                   COALESCE(SUM(u.estimated_cost_micro_usd), 0)
            FROM usage_records u
            INNER JOIN task_tree tt ON u.task_id = tt.id
            "#,
        )
        .bind(task_id)
        .fetch_one(self.db.read_pool())
        .await?;

        Ok(TaskUsageRollup {
            task_id: task_id.to_string(),
            direct_input_tokens: direct_in,
            direct_output_tokens: direct_out,
            direct_cost_micro_usd: direct_cost,
            subagent_input_tokens: (total_in - direct_in).max(0),
            subagent_output_tokens: (total_out - direct_out).max(0),
            subagent_cost_micro_usd: (total_cost - direct_cost).max(0),
            total_input_tokens: total_in,
            total_output_tokens: total_out,
            total_cost_micro_usd: total_cost,
        })
    }
}

/// Evaluates `W42` Compute Budget limits strictly from persisted `usage_records` and `compute_budgets`.
/// Completely isolated from World/Progression `W32` Mana.
#[derive(Clone)]
pub struct ComputeBudgetChecker {
    db: Database,
}

impl ComputeBudgetChecker {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub async fn check(
        &self,
        task_id: &str,
        agent_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<BudgetCheckOutcome> {
        let budgets = sqlx::query(
            r#"
            SELECT id, scope_type, scope_id, period, max_tokens, max_cost_micro_usd, action_on_exceed
            FROM compute_budgets
            WHERE enabled = 1
              AND (
                    (scope_type = 'global' AND scope_id = 'global')
                 OR (scope_type = 'agent' AND scope_id = ?)
                 OR (scope_type = 'task' AND scope_id = ?)
                 OR (scope_type = 'workspace' AND scope_id = ?)
              )
            "#,
        )
        .bind(agent_id)
        .bind(task_id)
        .bind(workspace_id.unwrap_or(""))
        .fetch_all(self.db.read_pool())
        .await?;

        if budgets.is_empty() {
            return Ok(BudgetCheckOutcome::WithinBudget);
        }

        let now = chrono::Utc::now();
        let day_start = now.format("%Y-%m-%dT00:00:00.000Z").to_string();
        let month_start = format!("{:04}-{:02}-01T00:00:00.000Z", now.year(), now.month());

        for row in budgets {
            let budget_id: String = row.get("id");
            let scope_type: String = row.get("scope_type");
            let scope_id: String = row.get("scope_id");
            let period: String = row.get("period");
            let max_tokens: Option<i64> = row.get("max_tokens");
            let max_cost: Option<i64> = row.get("max_cost_micro_usd");
            let action_str: String = row.get("action_on_exceed");
            let action = if action_str == "fail" {
                BudgetActionOnExceed::Fail
            } else {
                BudgetActionOnExceed::Pause
            };

            let since = match period.as_str() {
                "daily" => Some(day_start.as_str()),
                "monthly" => Some(month_start.as_str()),
                _ => None,
            };

            let (used_tokens, used_cost) = self
                .query_usage_totals(&scope_type, &scope_id, task_id, since)
                .await?;

            if let Some(cap) = max_tokens
                && used_tokens >= cap
            {
                return Ok(BudgetCheckOutcome::Exceeded {
                    budget_id,
                    scope_type: scope_type.clone(),
                    period: period.clone(),
                    action_on_exceed: action,
                    reason: format!(
                        "token budget exceeded for {scope_type} ({period}): {used_tokens} >= {cap}"
                    ),
                });
            }

            if let Some(cap) = max_cost
                && used_cost >= cap
            {
                return Ok(BudgetCheckOutcome::Exceeded {
                    budget_id,
                    scope_type: scope_type.clone(),
                    period: period.clone(),
                    action_on_exceed: action,
                    reason: format!(
                        "cost budget exceeded for {scope_type} ({period}): {used_cost} >= {cap} micro-USD"
                    ),
                });
            }
        }

        Ok(BudgetCheckOutcome::WithinBudget)
    }

    async fn query_usage_totals(
        &self,
        scope_type: &str,
        scope_id: &str,
        task_id: &str,
        since_iso: Option<&str>,
    ) -> Result<(i64, i64)> {
        let since = since_iso.unwrap_or("1970-01-01T00:00:00.000Z");

        let (tokens, cost): (i64, i64) = match scope_type {
            "global" => {
                sqlx::query_as(
                    "SELECT COALESCE(SUM(input_tokens + output_tokens), 0), COALESCE(SUM(estimated_cost_micro_usd), 0) FROM usage_records WHERE created_at >= ?",
                )
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "agent" => {
                sqlx::query_as(
                    "SELECT COALESCE(SUM(input_tokens + output_tokens), 0), COALESCE(SUM(estimated_cost_micro_usd), 0) FROM usage_records WHERE agent_id = ? AND created_at >= ?",
                )
                .bind(scope_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "task" => {
                sqlx::query_as(
                    r#"
                    WITH RECURSIVE task_tree(id) AS (
                        SELECT ?
                        UNION ALL
                        SELECT t.id
                        FROM tasks t
                        INNER JOIN task_tree tt ON t.parent_task_id = tt.id
                    )
                    SELECT COALESCE(SUM(u.input_tokens + u.output_tokens), 0),
                           COALESCE(SUM(u.estimated_cost_micro_usd), 0)
                    FROM usage_records u
                    INNER JOIN task_tree tt ON u.task_id = tt.id
                    WHERE u.created_at >= ?
                    "#,
                )
                .bind(task_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            "workspace" => {
                sqlx::query_as(
                    r#"
                    SELECT COALESCE(SUM(u.input_tokens + u.output_tokens), 0),
                           COALESCE(SUM(u.estimated_cost_micro_usd), 0)
                    FROM usage_records u
                    INNER JOIN tasks t ON t.id = u.task_id
                    WHERE t.workspace_id = ? AND u.created_at >= ?
                    "#,
                )
                .bind(scope_id)
                .bind(since)
                .fetch_one(self.db.read_pool())
                .await?
            }
            _ => (0, 0),
        };

        Ok((tokens, cost))
    }
}
