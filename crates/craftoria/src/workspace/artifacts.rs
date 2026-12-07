use std::path::{Path, PathBuf};

use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::{Database, insert_outbox_event};
use crate::workspace::checkpoint::sha256_hex;
use crate::workspace::models::{
    ArtifactDownload, ArtifactRecord, CreateArtifactInput, CreateWorkspaceArtifactInput,
    atomic_write_bytes,
};

/// Authoritative `G5` Artifact Storage service owning deliverable files & SQLite `artifacts` metadata.
#[derive(Clone)]
pub struct ArtifactService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    artifacts_dir: PathBuf,
}

impl ArtifactService {
    pub fn new(db: Database, events: EventBus, audit: AuditLogger, artifacts_dir: PathBuf) -> Self {
        Self {
            db,
            events,
            audit,
            artifacts_dir,
        }
    }

    pub fn artifacts_dir(&self) -> &Path {
        &self.artifacts_dir
    }

    pub async fn create_artifact(&self, input: CreateArtifactInput) -> Result<ArtifactRecord> {
        let safe_filename = sanitize_artifact_filename(&input.filename);
        let mime_type = input
            .mime_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| infer_mime_type(&safe_filename));

        // Verify referenced workspace / session / task if supplied.
        if let Some(tid) = &input.task_id {
            let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM tasks WHERE id = ?")
                .bind(tid)
                .fetch_optional(self.db.read_pool())
                .await?;
            if exists.is_none() {
                return Err(CraftoriaError::not_found(
                    "TASK_NOT_FOUND",
                    format!("task '{tid}' not found"),
                ));
            }
        }
        if let Some(ws_id) = &input.workspace_id {
            let exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM workspaces WHERE id = ?")
                    .bind(ws_id)
                    .fetch_optional(self.db.read_pool())
                    .await?;
            if exists.is_none() {
                return Err(CraftoriaError::not_found(
                    "WORKSPACE_NOT_FOUND",
                    format!("workspace '{ws_id}' not found"),
                ));
            }
        }
        if let Some(sess_id) = &input.session_id {
            let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM sessions WHERE id = ?")
                .bind(sess_id)
                .fetch_optional(self.db.read_pool())
                .await?;
            if exists.is_none() {
                return Err(CraftoriaError::not_found(
                    "SESSION_NOT_FOUND",
                    format!("session '{sess_id}' not found"),
                ));
            }
        }

        tokio::fs::create_dir_all(&self.artifacts_dir)
            .await
            .map_err(|e| {
                CraftoriaError::Storage(format!("failed to create artifacts directory: {e}"))
            })?;
        let canon_dir = std::fs::canonicalize(&self.artifacts_dir).map_err(|e| {
            CraftoriaError::Storage(format!("failed to canonicalize artifacts directory: {e}"))
        })?;

        let artifact_id = format!("art_{}", new_id());
        let storage_path = canon_dir.join(format!("{artifact_id}_{safe_filename}"));
        if !storage_path.starts_with(&canon_dir) {
            return Err(CraftoriaError::forbidden(
                "ARTIFACT_BOUNDARY_VIOLATION",
                "artifact path escaped artifact storage root",
            ));
        }

        let checksum_sha256 = sha256_hex(&input.content_bytes);
        let size_bytes = input.content_bytes.len() as i64;
        atomic_write_bytes(&storage_path, &input.content_bytes).await?;

        let storage_path_str = storage_path.to_string_lossy().into_owned();
        let now = now_utc_iso();

        let next_version: i64 = sqlx::query_scalar(
            r#"
            SELECT COALESCE(MAX(version), 0) + 1
            FROM artifacts
            WHERE filename = ?
              AND COALESCE(workspace_id, '') = COALESCE(?, '')
              AND COALESCE(task_id, '') = COALESCE(?, '')
            "#,
        )
        .bind(&safe_filename)
        .bind(&input.workspace_id)
        .bind(&input.task_id)
        .fetch_one(self.db.read_pool())
        .await?;

        let evt = EventEnvelope::new(
            "artifact.created",
            "artifact-svc",
            SourceDomain::Agent,
            artifact_id.clone(),
            input.correlation_id.clone(),
            None,
            serde_json::json!({
                "artifact_id": artifact_id,
                "task_id": input.task_id,
                "session_id": input.session_id,
                "workspace_id": input.workspace_id,
                "filename": safe_filename,
                "mime_type": mime_type,
                "size_bytes": size_bytes,
                "checksum_sha256": checksum_sha256,
                "version": next_version,
            }),
        );

        let write_res: Result<()> = async {
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                r#"
                INSERT INTO artifacts (
                    id, task_id, session_id, workspace_id, filename, mime_type,
                    size_bytes, storage_path, checksum_sha256, version, title, description, created_at
                ) VALUES (
                    ?, (SELECT id FROM tasks WHERE id = ?), ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?
                )
                "#,
            )
            .bind(&artifact_id)
            .bind(input.task_id.as_deref().unwrap_or(""))
            .bind(&input.session_id)
            .bind(&input.workspace_id)
            .bind(&safe_filename)
            .bind(&mime_type)
            .bind(size_bytes)
            .bind(&storage_path_str)
            .bind(&checksum_sha256)
            .bind(next_version)
            .bind(&input.title)
            .bind(&input.description)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            insert_outbox_event(&mut tx, &evt).await?;
            tx.commit().await?;
            Ok(())
        }
        .await;

        if let Err(e) = write_res {
            let _ = tokio::fs::remove_file(&storage_path).await;
            return Err(e);
        }

        self.events.publish(evt);

        Ok(ArtifactRecord {
            id: artifact_id,
            task_id: input.task_id,
            session_id: input.session_id,
            workspace_id: input.workspace_id,
            filename: safe_filename,
            mime_type,
            size_bytes,
            storage_path: storage_path_str,
            checksum_sha256,
            version: next_version,
            title: input.title,
            description: input.description,
            file_exists: true,
            created_at: now,
        })
    }

    /// Save an existing workspace file as a tracked deliverable in `ArtifactService` (`G5`).
    pub async fn create_from_workspace_file(
        &self,
        input: CreateWorkspaceArtifactInput,
    ) -> Result<ArtifactRecord> {
        let root_str: String = sqlx::query_scalar("SELECT root_path FROM workspaces WHERE id = ?")
            .bind(&input.workspace_id)
            .fetch_optional(self.db.read_pool())
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "WORKSPACE_NOT_FOUND",
                    format!("workspace '{}' not found", input.workspace_id),
                )
            })?;
        let safe_src = canonicalize_in_workspace(Path::new(&root_str), &input.rel_path, false)?;
        let meta = tokio::fs::metadata(&safe_src).await.map_err(|e| {
            CraftoriaError::not_found(
                "FILE_NOT_FOUND",
                format!("cannot stat '{}': {e}", input.rel_path),
            )
        })?;
        if meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!(
                    "'{}' is a directory; cannot save directory as artifact",
                    input.rel_path
                ),
            ));
        }

        let bytes = tokio::fs::read(&safe_src).await.map_err(|e| {
            CraftoriaError::Storage(format!("failed reading source workspace file: {e}"))
        })?;
        let filename = input
            .filename_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                safe_src
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("artifact.bin")
                    .to_string()
            });

        self.create_artifact(CreateArtifactInput {
            task_id: input.task_id,
            session_id: input.session_id,
            workspace_id: Some(input.workspace_id),
            filename,
            mime_type: input.mime_type,
            content_bytes: bytes,
            title: input.title,
            description: input.description,
            correlation_id: input.correlation_id,
        })
        .await
    }

    pub async fn list_artifacts(
        &self,
        task_id: Option<&str>,
        workspace_id: Option<&str>,
        session_id: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<ArtifactRecord>, Option<String>)> {
        let cap = limit.clamp(1, 200) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, session_id, workspace_id, filename, mime_type,
                   size_bytes, storage_path, checksum_sha256, version, title, description, created_at
            FROM artifacts
            WHERE (? IS NULL OR task_id = ?)
              AND (? IS NULL OR workspace_id = ?)
              AND (? IS NULL OR session_id = ?)
              AND (? IS NULL OR created_at < ?)
            ORDER BY created_at DESC, id DESC
            LIMIT ?
            "#,
        )
        .bind(task_id)
        .bind(task_id)
        .bind(workspace_id)
        .bind(workspace_id)
        .bind(session_id)
        .bind(session_id)
        .bind(cursor)
        .bind(cursor)
        .bind(cap + 1)
        .fetch_all(self.db.read_pool())
        .await?;

        let mut items: Vec<ArtifactRecord> = rows.into_iter().map(row_to_artifact).collect();
        let next_cursor = if items.len() as i64 > cap {
            items.pop();
            items.last().map(|a| a.created_at.clone())
        } else {
            None
        };
        Ok((items, next_cursor))
    }

    pub async fn get_artifact(&self, artifact_id: &str) -> Result<ArtifactRecord> {
        let row = sqlx::query(
            r#"
            SELECT id, task_id, session_id, workspace_id, filename, mime_type,
                   size_bytes, storage_path, checksum_sha256, version, title, description, created_at
            FROM artifacts
            WHERE id = ?
            "#,
        )
        .bind(artifact_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "ARTIFACT_NOT_FOUND",
                format!("artifact '{artifact_id}' not found"),
            )
        })?;
        Ok(row_to_artifact(row))
    }

    /// Load raw artifact bytes and verify SHA-256 checksum & storage containment (`G5`).
    pub async fn load_for_download(&self, artifact_id: &str) -> Result<ArtifactDownload> {
        let record = self.get_artifact(artifact_id).await?;
        let storage_path = PathBuf::from(&record.storage_path);
        let canon_path = tokio::fs::canonicalize(&storage_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CraftoriaError::not_found(
                    "ARTIFACT_FILE_MISSING",
                    format!("artifact file for '{artifact_id}' is missing on disk"),
                )
            } else {
                CraftoriaError::Storage(format!("failed accessing artifact file: {e}"))
            }
        })?;

        if !self
            .is_authorized_storage_path(&canon_path, record.workspace_id.as_deref())
            .await?
        {
            return Err(CraftoriaError::forbidden(
                "ARTIFACT_BOUNDARY_VIOLATION",
                "artifact storage path is outside permitted artifact directories",
            ));
        }

        let bytes = tokio::fs::read(&canon_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CraftoriaError::not_found(
                    "ARTIFACT_FILE_MISSING",
                    format!("artifact file for '{artifact_id}' is missing on disk"),
                )
            } else {
                CraftoriaError::Storage(format!("failed reading artifact file: {e}"))
            }
        })?;

        let actual_sha = sha256_hex(&bytes);
        if actual_sha != record.checksum_sha256 || (bytes.len() as i64) != record.size_bytes {
            return Err(CraftoriaError::conflict(
                "ARTIFACT_INTEGRITY_ERROR",
                format!("artifact '{artifact_id}' failed checksum or size integrity verification"),
            ));
        }

        let safe_disposition_filename = sanitize_disposition_filename(&record.filename);
        Ok(ArtifactDownload {
            record,
            bytes,
            safe_disposition_filename,
        })
    }

    pub async fn delete_artifact(
        &self,
        artifact_id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let record = self.get_artifact(artifact_id).await?;
        let storage_path = PathBuf::from(&record.storage_path);

        if let Ok(canon_path) = tokio::fs::canonicalize(&storage_path).await {
            if !self
                .is_authorized_storage_path(&canon_path, record.workspace_id.as_deref())
                .await?
            {
                return Err(CraftoriaError::forbidden(
                    "ARTIFACT_BOUNDARY_VIOLATION",
                    "artifact storage path is outside permitted artifact directories",
                ));
            }
            if let Err(e) = tokio::fs::remove_file(&canon_path).await
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(CraftoriaError::Storage(format!(
                    "failed deleting artifact file: {e}"
                )));
            }
        }

        let evt = EventEnvelope::new(
            "artifact.deleted",
            "artifact-svc",
            SourceDomain::Agent,
            artifact_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "artifact_id": artifact_id,
                "workspace_id": record.workspace_id,
                "task_id": record.task_id,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM artifacts WHERE id = ?")
            .bind(artifact_id)
            .execute(&mut *tx)
            .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "artifact.deleted".to_string(),
                    target_resource: format!("artifact:{artifact_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "filename": record.filename,
                        "workspace_id": record.workspace_id,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);
        Ok(())
    }

    async fn is_authorized_storage_path(
        &self,
        canon_path: &Path,
        workspace_id: Option<&str>,
    ) -> Result<bool> {
        if let Ok(canon_base) = std::fs::canonicalize(&self.artifacts_dir)
            && canon_path.starts_with(&canon_base)
        {
            return Ok(true);
        }
        if let Ok(canon_tmp) =
            std::fs::canonicalize(std::env::temp_dir().join("craftoria_artifacts"))
            && canon_path.starts_with(&canon_tmp)
        {
            return Ok(true);
        }
        if let Some(ws_id) = workspace_id
            && let Some(ws_root) =
                sqlx::query_scalar::<_, String>("SELECT root_path FROM workspaces WHERE id = ?")
                    .bind(ws_id)
                    .fetch_optional(self.db.read_pool())
                    .await?
            && let Ok(canon_ws_art) =
                std::fs::canonicalize(PathBuf::from(ws_root).join(".craftoria").join("artifacts"))
            && canon_path.starts_with(&canon_ws_art)
        {
            return Ok(true);
        }
        Ok(false)
    }
}

pub fn sanitize_artifact_filename(raw: &str) -> String {
    let base = raw
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("artifact.bin");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let no_dots = cleaned.trim_start_matches('.');
    let final_name = if no_dots.is_empty() || no_dots == "." || no_dots == ".." {
        "artifact.bin".to_string()
    } else {
        no_dots.chars().take(120).collect()
    };
    final_name
}

fn sanitize_disposition_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/' | ';'))
        .collect();
    if cleaned.is_empty() {
        "artifact.bin".to_string()
    } else {
        cleaned
    }
}

fn infer_mime_type(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".md") || lower.ends_with(".markdown") {
        "text/markdown".to_string()
    } else if lower.ends_with(".txt") || lower.ends_with(".log") {
        "text/plain".to_string()
    } else if lower.ends_with(".json") {
        "application/json".to_string()
    } else if lower.ends_with(".csv") {
        "text/csv".to_string()
    } else if lower.ends_with(".html") || lower.ends_with(".htm") {
        "text/html".to_string()
    } else if lower.ends_with(".png") {
        "image/png".to_string()
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg".to_string()
    } else if lower.ends_with(".webp") {
        "image/webp".to_string()
    } else if lower.ends_with(".svg") {
        "image/svg+xml".to_string()
    } else if lower.ends_with(".pdf") {
        "application/pdf".to_string()
    } else if lower.ends_with(".docx") {
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string()
    } else if lower.ends_with(".wav") {
        "audio/wav".to_string()
    } else if lower.ends_with(".mp3") {
        "audio/mpeg".to_string()
    } else if lower.ends_with(".ogg") {
        "audio/ogg".to_string()
    } else if lower.ends_with(".m4a") {
        "audio/mp4".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

fn row_to_artifact(r: sqlx::sqlite::SqliteRow) -> ArtifactRecord {
    let storage_path: String = r.get("storage_path");
    let file_exists = Path::new(&storage_path).is_file();
    ArtifactRecord {
        id: r.get("id"),
        task_id: r.get("task_id"),
        session_id: r.get("session_id"),
        workspace_id: r.get("workspace_id"),
        filename: r.get("filename"),
        mime_type: r.get("mime_type"),
        size_bytes: r.get("size_bytes"),
        storage_path,
        checksum_sha256: r.get("checksum_sha256"),
        version: r.get("version"),
        title: r.get("title"),
        description: r.get("description"),
        file_exists,
        created_at: r.get("created_at"),
    }
}
