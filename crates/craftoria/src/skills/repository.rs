use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{QueryBuilder, Row, Sqlite};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::skills::model::{
    SkillApprovalStatus, SkillDiscoveryQuery, SkillRecord, SkillSourceType, SkillValidationStatus,
};
use crate::storage::Database;

#[derive(Debug, Clone)]
pub struct InsertSkillRow {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub source_type: SkillSourceType,
    pub file_path: String,
    pub metadata_json: Value,
    pub validation_status: SkillValidationStatus,
    pub validation_errors_json: Option<Value>,
    pub approval_status: SkillApprovalStatus,
    pub enabled: bool,
}

#[derive(Clone)]
pub struct SkillRepository {
    db: Database,
}

impl SkillRepository {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub async fn get_by_id(&self, id: &str) -> Result<Option<SkillRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, version, description, source_type, file_path, metadata_json,
                   validation_status, validation_errors_json, approval_status, enabled,
                   created_at, updated_at
            FROM skills WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_skill))
    }

    pub async fn get_by_name(&self, name: &str) -> Result<Option<SkillRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, version, description, source_type, file_path, metadata_json,
                   validation_status, validation_errors_json, approval_status, enabled,
                   created_at, updated_at
            FROM skills WHERE name = ?
            "#,
        )
        .bind(name)
        .fetch_optional(self.db.read_pool())
        .await?;

        Ok(row.map(row_to_skill))
    }

    pub async fn get_by_id_or_name(&self, id_or_name: &str) -> Result<Option<SkillRecord>> {
        if let Some(s) = self.get_by_id(id_or_name).await? {
            return Ok(Some(s));
        }
        self.get_by_name(id_or_name).await
    }

    pub async fn find_idempotency(
        &self,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<SkillRecord>> {
        let row = sqlx::query(
            "SELECT request_hash, skill_id FROM skill_idempotency_records WHERE idempotency_key = ?",
        )
        .bind(key)
        .fetch_optional(self.db.read_pool())
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        let stored_hash: String = row.get("request_hash");
        if stored_hash != request_hash {
            return Err(CraftoriaError::conflict(
                "IDEMPOTENCY_KEY_CONFLICT",
                "Idempotency-Key was already used with a different skill payload",
            ));
        }
        let skill_id: String = row.get("skill_id");
        self.get_by_id(&skill_id).await
    }

    pub async fn insert_in_tx(
        &self,
        conn: &mut sqlx::SqliteConnection,
        row: &InsertSkillRow,
        idempotency: Option<(&str, &str)>,
    ) -> Result<()> {
        let now = now_utc_iso();
        let meta_str = serde_json::to_string(&row.metadata_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize metadata_json: {e}")))?;
        let errs_str = row
            .validation_errors_json
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::Internal(format!("serialize validation_errors: {e}")))?;

        let res = sqlx::query(
            r#"
            INSERT INTO skills (
                id, name, version, description, source_type, file_path, metadata_json,
                validation_status, validation_errors_json, approval_status, enabled,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&row.id)
        .bind(&row.name)
        .bind(&row.version)
        .bind(&row.description)
        .bind(row.source_type.as_str())
        .bind(&row.file_path)
        .bind(&meta_str)
        .bind(row.validation_status.as_str())
        .bind(&errs_str)
        .bind(row.approval_status.as_str())
        .bind(if row.enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(&now)
        .execute(&mut *conn)
        .await;

        if let Err(sqlx::Error::Database(db_err)) = &res
            && db_err.message().contains("UNIQUE")
        {
            return Err(CraftoriaError::conflict(
                "SKILL_NAME_CONFLICT",
                format!("skill '{}' already exists", row.name),
            ));
        }
        res?;

        if let Some((idem_key, req_hash)) = idempotency {
            sqlx::query(
                r#"
                INSERT INTO skill_idempotency_records (idempotency_key, request_hash, skill_id, created_at)
                VALUES (?, ?, ?, ?)
                "#,
            )
            .bind(idem_key)
            .bind(req_hash)
            .bind(&row.id)
            .bind(&now)
            .execute(&mut *conn)
            .await?;
        }

        Ok(())
    }

    pub async fn update_validation_in_tx(
        &self,
        conn: &mut sqlx::SqliteConnection,
        skill_id: &str,
        status: SkillValidationStatus,
        errors_json: Option<&Value>,
        force_disable: bool,
    ) -> Result<()> {
        let now = now_utc_iso();
        let errs_str = errors_json
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::Internal(format!("serialize validation_errors: {e}")))?;

        if force_disable {
            sqlx::query(
                r#"
                UPDATE skills
                SET validation_status = ?, validation_errors_json = ?, enabled = 0, updated_at = ?
                WHERE id = ?
                "#,
            )
            .bind(status.as_str())
            .bind(&errs_str)
            .bind(&now)
            .bind(skill_id)
            .execute(conn)
            .await?;
        } else {
            sqlx::query(
                r#"
                UPDATE skills
                SET validation_status = ?, validation_errors_json = ?, updated_at = ?
                WHERE id = ?
                "#,
            )
            .bind(status.as_str())
            .bind(&errs_str)
            .bind(&now)
            .bind(skill_id)
            .execute(conn)
            .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_content_in_tx(
        &self,
        conn: &mut sqlx::SqliteConnection,
        skill_id: &str,
        version: &str,
        description: &str,
        metadata_json: &Value,
        validation_status: SkillValidationStatus,
        validation_errors_json: Option<&Value>,
        approval_status: SkillApprovalStatus,
        enabled: bool,
    ) -> Result<()> {
        let now = now_utc_iso();
        let meta_str = serde_json::to_string(metadata_json)
            .map_err(|e| CraftoriaError::Internal(format!("serialize metadata_json: {e}")))?;
        let errs_str = validation_errors_json
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CraftoriaError::Internal(format!("serialize validation_errors: {e}")))?;

        sqlx::query(
            r#"
            UPDATE skills
            SET version = ?, description = ?, metadata_json = ?,
                validation_status = ?, validation_errors_json = ?,
                approval_status = ?, enabled = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(version)
        .bind(description)
        .bind(&meta_str)
        .bind(validation_status.as_str())
        .bind(&errs_str)
        .bind(approval_status.as_str())
        .bind(if enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(skill_id)
        .execute(conn)
        .await?;
        Ok(())
    }

    pub async fn update_activation_in_tx(
        &self,
        conn: &mut sqlx::SqliteConnection,
        skill_id: &str,
        approval_status: SkillApprovalStatus,
        enabled: bool,
    ) -> Result<()> {
        let now = now_utc_iso();
        sqlx::query(
            "UPDATE skills SET approval_status = ?, enabled = ?, updated_at = ? WHERE id = ?",
        )
        .bind(approval_status.as_str())
        .bind(if enabled { 1i64 } else { 0i64 })
        .bind(&now)
        .bind(skill_id)
        .execute(conn)
        .await?;
        Ok(())
    }

    pub async fn delete_in_tx(
        &self,
        conn: &mut sqlx::SqliteConnection,
        skill_id: &str,
    ) -> Result<bool> {
        let res = sqlx::query("DELETE FROM skills WHERE id = ?")
            .bind(skill_id)
            .execute(conn)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Query skills using SQLite FTS5 (`skills_fts`) when a text search query is present,
    /// returning `(SkillRecord, relevance_score)` sorted by relevance or name.
    pub async fn search(
        &self,
        query: &SkillDiscoveryQuery,
        fts_expr: Option<&str>,
    ) -> Result<Vec<(SkillRecord, f64)>> {
        let limit = query.limit.clamp(1, 200) as i64;

        let mut qb: QueryBuilder<'_, Sqlite> = if let Some(expr) = fts_expr {
            let mut q = QueryBuilder::new(
                r#"
                SELECT s.id, s.name, s.version, s.description, s.source_type, s.file_path,
                       s.metadata_json, s.validation_status, s.validation_errors_json,
                       s.approval_status, s.enabled, s.created_at, s.updated_at,
                       -bm25(skills_fts, 3.0, 2.0, 1.0) AS relevance_score
                FROM skills_fts
                INNER JOIN skills s ON s.rowid = skills_fts.rowid
                WHERE skills_fts MATCH 
                "#,
            );
            q.push_bind(expr.to_string());
            q
        } else {
            QueryBuilder::new(
                r#"
                SELECT s.id, s.name, s.version, s.description, s.source_type, s.file_path,
                       s.metadata_json, s.validation_status, s.validation_errors_json,
                       s.approval_status, s.enabled, s.created_at, s.updated_at,
                       0.0 AS relevance_score
                FROM skills s
                WHERE 1 = 1
                "#,
            )
        };

        if let Some(enabled) = query.enabled {
            qb.push(" AND s.enabled = ");
            qb.push_bind(if enabled { 1i64 } else { 0i64 });
        }
        if let Some(vs) = query.validation_status {
            qb.push(" AND s.validation_status = ");
            qb.push_bind(vs.as_str().to_string());
        }
        if let Some(aps) = query.approval_status {
            qb.push(" AND s.approval_status = ");
            qb.push_bind(aps.as_str().to_string());
        }
        if let Some(st) = query.source_type {
            qb.push(" AND s.source_type = ");
            qb.push_bind(st.as_str().to_string());
        }

        if fts_expr.is_some() {
            qb.push(" ORDER BY relevance_score DESC, s.name ASC LIMIT ");
        } else {
            qb.push(" ORDER BY s.name ASC LIMIT ");
        }
        qb.push_bind(limit);

        let rows = qb.build().fetch_all(self.db.read_pool()).await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let score: f64 = row.get("relevance_score");
            let rec = row_to_skill(row);

            if let Some(ref cat) = query.category {
                let rec_cat = rec
                    .metadata_json
                    .get("category")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !rec_cat.eq_ignore_ascii_case(cat.trim()) {
                    continue;
                }
            }

            if let Some(ref tag) = query.tag {
                let needle = tag.trim().to_lowercase();
                let has_tag = rec
                    .metadata_json
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .any(|t| t.to_lowercase() == needle)
                    })
                    .unwrap_or(false);
                if !has_tag {
                    continue;
                }
            }

            if let Some(ref tool) = query.required_tool {
                let has_tool = rec
                    .metadata_json
                    .get("required_tools")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_str()).any(|t| t == tool))
                    .unwrap_or(false);
                if !has_tool {
                    continue;
                }
            }

            out.push((rec, score));
        }

        Ok(out)
    }

    pub fn new_skill_id() -> String {
        format!("sk_{}", new_id())
    }
}

pub fn compute_skill_request_hash(
    name: Option<&str>,
    source_type: SkillSourceType,
    content_markdown: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source_type.as_str().as_bytes());
    hasher.update(b":");
    hasher.update(name.unwrap_or("").as_bytes());
    hasher.update(b":");
    hasher.update(content_markdown.as_bytes());
    hex::encode(hasher.finalize())
}

fn row_to_skill(r: sqlx::sqlite::SqliteRow) -> SkillRecord {
    let source_str: String = r.get("source_type");
    let meta_str: String = r.get("metadata_json");
    let val_status_str: String = r.get("validation_status");
    let val_errs_str: Option<String> = r.get("validation_errors_json");
    let apr_status_str: String = r.get("approval_status");

    SkillRecord {
        id: r.get("id"),
        name: r.get("name"),
        version: r.get("version"),
        description: r.get("description"),
        source_type: source_str.parse().unwrap_or(SkillSourceType::Custom),
        file_path: r.get("file_path"),
        metadata_json: serde_json::from_str(&meta_str).unwrap_or(serde_json::json!({})),
        validation_status: val_status_str
            .parse()
            .unwrap_or(SkillValidationStatus::Pending),
        validation_errors_json: val_errs_str.and_then(|s| serde_json::from_str(&s).ok()),
        approval_status: apr_status_str
            .parse()
            .unwrap_or(SkillApprovalStatus::Pending),
        enabled: r.get::<i64, _>("enabled") == 1,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}
