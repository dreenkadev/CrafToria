use sqlx::{QueryBuilder, Row, Sqlite};

use crate::core::{new_uuid, now_utc_rfc3339, CraftoriaError};
use crate::storage::SqliteStorage;

use super::model::{
    MemoryHit, MemoryPage, MemoryRecord, MemoryScope, MemoryScopeType, MemoryTrustLevel,
};
use super::search::{MemoryCursor, NormalizedSearchQuery};

/// Parameters for persisting a validated, redacted memory inside a single transaction.
#[derive(Debug, Clone)]
pub struct PersistNewMemory {
    pub scope: MemoryScope,
    pub content_redacted: String,
    pub content_hash: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub expires_at: Option<String>,
    pub trust_level: MemoryTrustLevel,
    pub created_by_agent_id: Option<String>,
    pub deduplicate: bool,
    pub supersedes_memory_id: Option<String>,
    pub idempotency_key: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct PersistUpdateMemory {
    pub id: String,
    pub content_redacted: Option<String>,
    pub content_hash: Option<String>,
    pub tags: Option<Vec<String>>,
    pub expires_at: Option<Option<String>>,
    pub superseded_by: Option<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct PersistResult {
    pub memory: MemoryRecord,
    pub created: bool,
    pub deduplicated: bool,
}

/// SQLite repository owning all reads and serialized writes to `memories` and `memories_fts`.
#[derive(Debug, Clone)]
pub struct MemoryRepository {
    storage: SqliteStorage,
}

impl MemoryRepository {
    pub fn new(storage: SqliteStorage) -> Self {
        Self { storage }
    }

    pub async fn workspace_exists(&self, workspace_id: &str) -> Result<bool, CraftoriaError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspaces WHERE id = ?1")
            .bind(workspace_id)
            .fetch_one(self.storage.read_pool())
            .await?;
        Ok(count > 0)
    }

    pub async fn session_exists(&self, session_id: &str) -> Result<bool, CraftoriaError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = ?1")
            .bind(session_id)
            .fetch_one(self.storage.read_pool())
            .await?;
        Ok(count > 0)
    }

    pub async fn find_by_id(&self, id: &str) -> Result<Option<MemoryRecord>, CraftoriaError> {
        let row = sqlx::query(
            r#"
            SELECT id, scope_type, scope_id, content_redacted, tags_json,
                   source_session_id, expires_at, superseded_by, trust_level,
                   created_by_agent_id, created_at, updated_at
            FROM memories
            WHERE id = ?1
            "#,
        )
        .bind(id)
        .fetch_optional(self.storage.read_pool())
        .await?;

        row.map(|r| row_to_memory(&r)).transpose()
    }

    pub async fn insert_memory(
        &self,
        params: PersistNewMemory,
    ) -> Result<PersistResult, CraftoriaError> {
        self.storage
            .write_tx(move |tx| {
                Box::pin(async move {
                    let now = now_utc_rfc3339();

                    // 1. Check persisted Idempotency-Key if provided (`API-CONTRACT` Group G).
                    if let Some((ref key, ref req_hash)) = params.idempotency_key {
                        let existing_idem = sqlx::query(
                            r#"
                            SELECT scope_type, scope_id, request_hash, memory_id
                            FROM memory_idempotency_records
                            WHERE idempotency_key = ?1
                            "#,
                        )
                        .bind(key)
                        .fetch_optional(&mut **tx)
                        .await?;

                        if let Some(row) = existing_idem {
                            let stored_scope_type: String = row.try_get("scope_type")?;
                            let stored_scope_id: String = row.try_get("scope_id")?;
                            let stored_hash: String = row.try_get("request_hash")?;
                            let memory_id: String = row.try_get("memory_id")?;

                            if stored_hash != *req_hash
                                || stored_scope_type != params.scope.scope_type.as_str()
                                || stored_scope_id != params.scope.scope_id
                            {
                                return Err(CraftoriaError::Conflict {
                                    code: "IDEMPOTENCY_CONFLICT",
                                    message: "Idempotency-Key was already used with a different request payload."
                                        .to_owned(),
                                });
                            }

                            if let Some(existing_mem) = fetch_by_id_tx(tx, &memory_id).await? {
                                return Ok(PersistResult {
                                    memory: existing_mem,
                                    created: false,
                                    deduplicated: false,
                                });
                            }
                        }
                    }

                    // 2. Same-scope active content deduplication (`B6`).
                    if params.deduplicate {
                        let dup = sqlx::query(
                            r#"
                            SELECT id, scope_type, scope_id, content_redacted, tags_json,
                                   source_session_id, expires_at, superseded_by, trust_level,
                                   created_by_agent_id, created_at, updated_at
                            FROM memories
                            WHERE scope_type = ?1
                              AND scope_id = ?2
                              AND content_hash = ?3
                              AND superseded_by IS NULL
                              AND (expires_at IS NULL OR expires_at > ?4)
                            LIMIT 1
                            "#,
                        )
                        .bind(params.scope.scope_type.as_str())
                        .bind(&params.scope.scope_id)
                        .bind(&params.content_hash)
                        .bind(&now)
                        .fetch_optional(&mut **tx)
                        .await?;

                        if let Some(row) = dup {
                            let existing = row_to_memory(&row)?;
                            if let Some((ref key, ref req_hash)) = params.idempotency_key {
                                insert_idempotency_tx(
                                    tx,
                                    key,
                                    params.scope.scope_type.as_str(),
                                    &params.scope.scope_id,
                                    req_hash,
                                    &existing.id,
                                    &now,
                                )
                                .await?;
                            }
                            return Ok(PersistResult {
                                memory: existing,
                                created: false,
                                deduplicated: true,
                            });
                        }
                    }

                    // 3. Validate supersession target (must exist and belong to the same scope).
                    if let Some(ref old_id) = params.supersedes_memory_id {
                        let target = fetch_by_id_tx(tx, old_id).await?.ok_or_else(|| {
                            CraftoriaError::NotFound {
                                code: "MEMORY_NOT_FOUND",
                                message: format!("Superseded memory '{old_id}' does not exist."),
                            }
                        })?;
                        if target.scope_type != params.scope.scope_type
                            || target.scope_id != params.scope.scope_id
                        {
                            return Err(CraftoriaError::Forbidden {
                                code: "MEMORY_SCOPE_FORBIDDEN",
                                message:
                                    "Cannot supersede a memory outside the target scope."
                                        .to_owned(),
                            });
                        }
                    }

                    // 4. Insert new memory row (triggers `trg_memories_ai` -> `memories_fts`).
                    let new_id = new_uuid();
                    let tags_json = serde_json::to_string(&params.tags).map_err(|e| {
                        CraftoriaError::Internal(format!("tags serialization error: {e}"))
                    })?;

                    sqlx::query(
                        r#"
                        INSERT INTO memories (
                            id, scope_type, scope_id, content_redacted, tags_json,
                            source_session_id, expires_at, created_at, updated_at,
                            content_hash, superseded_by, trust_level, created_by_agent_id
                        )
                        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11, ?12)
                        "#,
                    )
                    .bind(&new_id)
                    .bind(params.scope.scope_type.as_str())
                    .bind(&params.scope.scope_id)
                    .bind(&params.content_redacted)
                    .bind(&tags_json)
                    .bind(&params.source_session_id)
                    .bind(&params.expires_at)
                    .bind(&now)
                    .bind(&now)
                    .bind(&params.content_hash)
                    .bind(params.trust_level.as_str())
                    .bind(&params.created_by_agent_id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_write_sqlx_error)?;

                    if let Some(ref old_id) = params.supersedes_memory_id {
                        sqlx::query(
                            "UPDATE memories SET superseded_by = ?1, updated_at = ?2 WHERE id = ?3",
                        )
                        .bind(&new_id)
                        .bind(&now)
                        .bind(old_id)
                        .execute(&mut **tx)
                        .await?;
                    }

                    if let Some((ref key, ref req_hash)) = params.idempotency_key {
                        insert_idempotency_tx(
                            tx,
                            key,
                            params.scope.scope_type.as_str(),
                            &params.scope.scope_id,
                            req_hash,
                            &new_id,
                            &now,
                        )
                        .await?;
                    }

                    let inserted = fetch_by_id_tx(tx, &new_id).await?.ok_or_else(|| {
                        CraftoriaError::Storage("inserted memory missing after insert".to_owned())
                    })?;

                    Ok(PersistResult {
                        memory: inserted,
                        created: true,
                        deduplicated: false,
                    })
                })
            })
            .await
    }

    pub async fn update_memory(
        &self,
        params: PersistUpdateMemory,
    ) -> Result<MemoryRecord, CraftoriaError> {
        self.storage
            .write_tx(move |tx| {
                Box::pin(async move {
                    let existing = fetch_by_id_tx(tx, &params.id).await?.ok_or_else(|| {
                        CraftoriaError::NotFound {
                            code: "MEMORY_NOT_FOUND",
                            message: "The requested memory does not exist.".to_owned(),
                        }
                    })?;

                    let now = now_utc_rfc3339();
                    let new_content = params
                        .content_redacted
                        .unwrap_or_else(|| existing.content.clone());
                    let new_hash = match params.content_hash {
                        Some(h) => h,
                        None => super::curation::compute_content_hash(&new_content),
                    };
                    let new_tags = params.tags.unwrap_or_else(|| existing.tags.clone());
                    let new_tags_json = serde_json::to_string(&new_tags).map_err(|e| {
                        CraftoriaError::Internal(format!("tags serialization error: {e}"))
                    })?;
                    let new_expires_at = params.expires_at.unwrap_or(existing.expires_at);
                    let new_superseded_by = params.superseded_by.unwrap_or(existing.superseded_by);

                    if let Some(ref sup_id) = new_superseded_by {
                        if sup_id == &existing.id {
                            return Err(CraftoriaError::validation_field(
                                "INVALID_SUPERSESSION",
                                "superseded_by",
                                "memory cannot supersede itself",
                                "A memory cannot reference itself as superseding.",
                            ));
                        }
                        let sup_target = fetch_by_id_tx(tx, sup_id).await?.ok_or_else(|| {
                            CraftoriaError::NotFound {
                                code: "MEMORY_NOT_FOUND",
                                message: format!("Superseding memory '{sup_id}' does not exist."),
                            }
                        })?;
                        if sup_target.scope_type != existing.scope_type
                            || sup_target.scope_id != existing.scope_id
                        {
                            return Err(CraftoriaError::Forbidden {
                                code: "MEMORY_SCOPE_FORBIDDEN",
                                message:
                                    "Cannot link supersession across different memory scopes."
                                        .to_owned(),
                            });
                        }
                    }

                    sqlx::query(
                        r#"
                        UPDATE memories
                        SET content_redacted = ?1,
                            content_hash = ?2,
                            tags_json = ?3,
                            expires_at = ?4,
                            superseded_by = ?5,
                            updated_at = ?6
                        WHERE id = ?7
                        "#,
                    )
                    .bind(&new_content)
                    .bind(&new_hash)
                    .bind(&new_tags_json)
                    .bind(&new_expires_at)
                    .bind(&new_superseded_by)
                    .bind(&now)
                    .bind(&params.id)
                    .execute(&mut **tx)
                    .await
                    .map_err(map_write_sqlx_error)?;

                    fetch_by_id_tx(tx, &params.id).await?.ok_or_else(|| {
                        CraftoriaError::Storage("updated memory missing after update".to_owned())
                    })
                })
            })
            .await
    }

    pub async fn delete_memory(&self, id: &str) -> Result<MemoryRecord, CraftoriaError> {
        let id_owned = id.to_owned();
        self.storage
            .write_tx(move |tx| {
                Box::pin(async move {
                    let existing = fetch_by_id_tx(tx, &id_owned).await?.ok_or_else(|| {
                        CraftoriaError::NotFound {
                            code: "MEMORY_NOT_FOUND",
                            message: "The requested memory does not exist.".to_owned(),
                        }
                    })?;

                    sqlx::query("DELETE FROM memories WHERE id = ?1")
                        .bind(&id_owned)
                        .execute(&mut **tx)
                        .await?;

                    Ok(existing)
                })
            })
            .await
    }

    pub async fn delete_by_scope(&self, scope: &MemoryScope) -> Result<u64, CraftoriaError> {
        let scope_type = scope.scope_type.as_str().to_owned();
        let scope_id = scope.scope_id.clone();
        self.storage
            .write_tx(move |tx| {
                Box::pin(async move {
                    let res =
                        sqlx::query("DELETE FROM memories WHERE scope_type = ?1 AND scope_id = ?2")
                            .bind(&scope_type)
                            .bind(&scope_id)
                            .execute(&mut **tx)
                            .await?;
                    Ok(res.rows_affected())
                })
            })
            .await
    }

    pub async fn purge_expired(&self) -> Result<u64, CraftoriaError> {
        self.storage
            .write_tx(move |tx| {
                Box::pin(async move {
                    let now = now_utc_rfc3339();
                    let res = sqlx::query(
                        "DELETE FROM memories WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                    )
                    .bind(&now)
                    .execute(&mut **tx)
                    .await?;
                    Ok(res.rows_affected())
                })
            })
            .await
    }

    pub async fn query_memories(
        &self,
        query: &NormalizedSearchQuery,
    ) -> Result<MemoryPage, CraftoriaError> {
        if let Some(ref fts_expr) = query.fts_match_expr {
            self.search_fts(query, fts_expr).await
        } else {
            self.list_recent(query).await
        }
    }

    async fn search_fts(
        &self,
        query: &NormalizedSearchQuery,
        fts_expr: &str,
    ) -> Result<MemoryPage, CraftoriaError> {
        let now = now_utc_rfc3339();
        let fetch_limit = (query.limit + 1) as i64;

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            r#"
            SELECT
                m.id, m.scope_type, m.scope_id, m.content_redacted, m.tags_json,
                m.source_session_id, m.expires_at, m.superseded_by, m.trust_level,
                m.created_by_agent_id, m.created_at, m.updated_at,
                (-bm25(memories_fts)) AS score
            FROM memories_fts
            JOIN memories m ON m.rowid = memories_fts.rowid
            WHERE memories_fts MATCH "#,
        );
        qb.push_bind(fts_expr);
        qb.push(" AND m.scope_type = ")
            .push_bind(query.scope.scope_type.as_str());
        qb.push(" AND m.scope_id = ")
            .push_bind(&query.scope.scope_id);

        if !query.include_expired {
            qb.push(" AND (m.expires_at IS NULL OR m.expires_at > ")
                .push_bind(&now)
                .push(")");
        }
        if !query.include_superseded {
            qb.push(" AND m.superseded_by IS NULL");
        }
        if !query.include_untrusted {
            qb.push(" AND m.trust_level != 'untrusted_external'");
        }
        for tag in &query.tags {
            qb.push(
                " AND EXISTS (SELECT 1 FROM json_each(m.tags_json) WHERE lower(json_each.value) = ",
            )
            .push_bind(tag)
            .push(")");
        }
        if let Some(MemoryCursor::Ranked {
            score_bits,
            ref updated_at,
            ref id,
        }) = query.cursor
        {
            let cursor_score = f64::from_bits(score_bits);
            qb.push(" AND ((-bm25(memories_fts)) < ")
                .push_bind(cursor_score)
                .push(" OR ((-bm25(memories_fts)) = ")
                .push_bind(cursor_score)
                .push(" AND (m.updated_at < ")
                .push_bind(updated_at)
                .push(" OR (m.updated_at = ")
                .push_bind(updated_at)
                .push(" AND m.id < ")
                .push_bind(id)
                .push("))))");
        }

        qb.push(" ORDER BY score DESC, m.updated_at DESC, m.id DESC LIMIT ")
            .push_bind(fetch_limit);

        let rows = qb.build().fetch_all(self.storage.read_pool()).await?;

        let mut hits = Vec::with_capacity(rows.len().min(query.limit));
        let has_more = rows.len() > query.limit;

        for row in rows.into_iter().take(query.limit) {
            let memory = row_to_memory(&row)?;
            let score: f64 = row.try_get("score")?;
            hits.push(MemoryHit {
                memory,
                relevance_score: score,
            });
        }

        let next_cursor = if has_more {
            hits.last()
                .map(|last| {
                    MemoryCursor::Ranked {
                        score_bits: last.relevance_score.to_bits(),
                        updated_at: last.memory.updated_at.clone(),
                        id: last.memory.id.clone(),
                    }
                    .encode()
                })
                .transpose()?
        } else {
            None
        };

        Ok(MemoryPage {
            items: hits,
            next_cursor,
        })
    }

    async fn list_recent(
        &self,
        query: &NormalizedSearchQuery,
    ) -> Result<MemoryPage, CraftoriaError> {
        let now = now_utc_rfc3339();
        let fetch_limit = (query.limit + 1) as i64;

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            r#"
            SELECT
                m.id, m.scope_type, m.scope_id, m.content_redacted, m.tags_json,
                m.source_session_id, m.expires_at, m.superseded_by, m.trust_level,
                m.created_by_agent_id, m.created_at, m.updated_at
            FROM memories m
            WHERE m.scope_type = "#,
        );
        qb.push_bind(query.scope.scope_type.as_str());
        qb.push(" AND m.scope_id = ")
            .push_bind(&query.scope.scope_id);

        if !query.include_expired {
            qb.push(" AND (m.expires_at IS NULL OR m.expires_at > ")
                .push_bind(&now)
                .push(")");
        }
        if !query.include_superseded {
            qb.push(" AND m.superseded_by IS NULL");
        }
        if !query.include_untrusted {
            qb.push(" AND m.trust_level != 'untrusted_external'");
        }
        for tag in &query.tags {
            qb.push(
                " AND EXISTS (SELECT 1 FROM json_each(m.tags_json) WHERE lower(json_each.value) = ",
            )
            .push_bind(tag)
            .push(")");
        }
        if let Some(MemoryCursor::Recent {
            ref updated_at,
            ref id,
        }) = query.cursor
        {
            qb.push(" AND (m.updated_at < ")
                .push_bind(updated_at)
                .push(" OR (m.updated_at = ")
                .push_bind(updated_at)
                .push(" AND m.id < ")
                .push_bind(id)
                .push("))");
        }

        qb.push(" ORDER BY m.updated_at DESC, m.id DESC LIMIT ")
            .push_bind(fetch_limit);

        let rows = qb.build().fetch_all(self.storage.read_pool()).await?;
        let has_more = rows.len() > query.limit;

        let mut hits = Vec::with_capacity(rows.len().min(query.limit));
        for row in rows.into_iter().take(query.limit) {
            let memory = row_to_memory(&row)?;
            hits.push(MemoryHit {
                memory,
                relevance_score: 0.0,
            });
        }

        let next_cursor = if has_more {
            hits.last()
                .map(|last| {
                    MemoryCursor::Recent {
                        updated_at: last.memory.updated_at.clone(),
                        id: last.memory.id.clone(),
                    }
                    .encode()
                })
                .transpose()?
        } else {
            None
        };

        Ok(MemoryPage {
            items: hits,
            next_cursor,
        })
    }
}

async fn fetch_by_id_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    id: &str,
) -> Result<Option<MemoryRecord>, CraftoriaError> {
    let row = sqlx::query(
        r#"
        SELECT id, scope_type, scope_id, content_redacted, tags_json,
               source_session_id, expires_at, superseded_by, trust_level,
               created_by_agent_id, created_at, updated_at
        FROM memories
        WHERE id = ?1
        "#,
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;

    row.map(|r| row_to_memory(&r)).transpose()
}

async fn insert_idempotency_tx(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    key: &str,
    scope_type: &str,
    scope_id: &str,
    request_hash: &str,
    memory_id: &str,
    created_at: &str,
) -> Result<(), CraftoriaError> {
    sqlx::query(
        r#"
        INSERT OR IGNORE INTO memory_idempotency_records (
            idempotency_key, scope_type, scope_id, request_hash, memory_id, created_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6)
        "#,
    )
    .bind(key)
    .bind(scope_type)
    .bind(scope_id)
    .bind(request_hash)
    .bind(memory_id)
    .bind(created_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn row_to_memory(row: &sqlx::sqlite::SqliteRow) -> Result<MemoryRecord, CraftoriaError> {
    let scope_type_raw: String = row.try_get("scope_type")?;
    let scope_type: MemoryScopeType = scope_type_raw.parse().map_err(|_| {
        CraftoriaError::Storage(format!(
            "invalid scope_type stored in memories: {scope_type_raw}"
        ))
    })?;

    let tags_json: String = row.try_get("tags_json")?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).map_err(|e| {
        CraftoriaError::Storage(format!("corrupt tags_json in memories: {e}"))
    })?;

    let trust_raw: String = row.try_get("trust_level")?;
    let trust_level: MemoryTrustLevel = trust_raw.parse()?;

    Ok(MemoryRecord {
        id: row.try_get("id")?,
        scope_type,
        scope_id: row.try_get("scope_id")?,
        content: row.try_get("content_redacted")?,
        tags,
        source_session_id: row.try_get("source_session_id")?,
        expires_at: row.try_get("expires_at")?,
        superseded_by: row.try_get("superseded_by")?,
        trust_level,
        created_by_agent_id: row.try_get("created_by_agent_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn map_write_sqlx_error(err: sqlx::Error) -> CraftoriaError {
    if let sqlx::Error::Database(ref db_err) = err {
        if db_err.is_foreign_key_violation() {
            return CraftoriaError::validation_field(
                "INVALID_REFERENCE",
                "source_session_id",
                "referenced session or entity does not exist",
                "Referenced session or entity does not exist.",
            );
        }
        if db_err.is_check_violation() {
            return CraftoriaError::validation_field(
                "CONSTRAINT_VIOLATION",
                "memory",
                "memory payload violates schema constraints",
                "Memory payload violates validation constraints.",
            );
        }
    }
    CraftoriaError::Storage(err.to_string())
}
