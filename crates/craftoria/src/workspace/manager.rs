use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use sqlx::Row;

use crate::contracts::extract_utf8_text_and_lines;
use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::{Database, insert_outbox_event};
use crate::workspace::checkpoint::{CheckpointService, sha256_hex};
use crate::workspace::models::{
    CreateWorkspaceInput, UpdateWorkspaceInput, WorkspaceFileContent, WorkspaceFileEntry,
    WorkspaceRecord, WorkspaceWriteOutcome, atomic_write_bytes,
};

/// Authoritative `G1` Workspace Management and `G2` workspace-scoped file service.
#[derive(Clone)]
pub struct WorkspaceService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    checkpoints: CheckpointService,
    db_path: PathBuf,
    max_file_read_bytes: usize,
}

impl WorkspaceService {
    pub fn new(
        db: Database,
        events: EventBus,
        audit: AuditLogger,
        checkpoints: CheckpointService,
        db_path: PathBuf,
        max_file_read_bytes: usize,
    ) -> Self {
        Self {
            db,
            events,
            audit,
            checkpoints,
            db_path,
            max_file_read_bytes: max_file_read_bytes.max(1024),
        }
    }

    pub async fn create_workspace(
        &self,
        input: CreateWorkspaceInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkspaceRecord> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_WORKSPACE_NAME",
                "workspace name cannot be empty",
            ));
        }

        let canonical_root = validate_workspace_root_path(&input.root_path, &self.db_path)?;

        if let Some(pid) = &input.default_profile_id {
            let prof_exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM permission_profiles WHERE id = ?")
                    .bind(pid)
                    .fetch_optional(self.db.read_pool())
                    .await?;
            if prof_exists.is_none() {
                return Err(CraftoriaError::validation(
                    "INVALID_PERMISSION_PROFILE",
                    format!("permission profile '{pid}' does not exist"),
                ));
            }
        }

        let root_str = canonical_root.to_string_lossy().into_owned();
        let dup: Option<(String,)> =
            sqlx::query_as("SELECT id FROM workspaces WHERE name = ? OR root_path = ?")
                .bind(&name)
                .bind(&root_str)
                .fetch_optional(self.db.read_pool())
                .await?;
        if dup.is_some() {
            return Err(CraftoriaError::conflict(
                "WORKSPACE_CONFLICT",
                "a workspace with this name or root_path is already registered",
            ));
        }

        let id = format!("ws_{}", new_id());
        let now = now_utc_iso();

        let evt = EventEnvelope::new(
            "workspace.created",
            "workspace-svc",
            SourceDomain::Agent,
            id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workspace_id": id,
                "name": name,
                "root_path": root_str,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            r#"
            INSERT INTO workspaces (
                id, name, root_path, description, default_profile_id, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&id)
        .bind(&name)
        .bind(&root_str)
        .bind(&input.description)
        .bind(&input.default_profile_id)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workspace.created".to_string(),
                    target_resource: format!("workspace:{id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({ "name": name, "root_path": root_str }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);

        Ok(WorkspaceRecord {
            id,
            name,
            root_path: root_str,
            description: input.description,
            default_profile_id: input.default_profile_id,
            accessible: true,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>> {
        let rows = sqlx::query(
            "SELECT id, name, root_path, description, default_profile_id, created_at, updated_at FROM workspaces ORDER BY created_at ASC, id ASC",
        )
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_workspace).collect())
    }

    pub async fn get_workspace(&self, workspace_id: &str) -> Result<WorkspaceRecord> {
        let row = sqlx::query(
            "SELECT id, name, root_path, description, default_profile_id, created_at, updated_at FROM workspaces WHERE id = ?",
        )
        .bind(workspace_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "WORKSPACE_NOT_FOUND",
                format!("workspace '{workspace_id}' not found"),
            )
        })?;
        Ok(row_to_workspace(row))
    }

    pub async fn update_workspace(
        &self,
        workspace_id: &str,
        input: UpdateWorkspaceInput,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkspaceRecord> {
        let existing = self.get_workspace(workspace_id).await?;
        let new_name = match input.name {
            Some(n) => {
                let trimmed = n.trim().to_string();
                if trimmed.is_empty() {
                    return Err(CraftoriaError::validation(
                        "INVALID_WORKSPACE_NAME",
                        "workspace name cannot be empty",
                    ));
                }
                trimmed
            }
            None => existing.name.clone(),
        };

        let new_root = match input.root_path {
            Some(rp) => validate_workspace_root_path(&rp, &self.db_path)?
                .to_string_lossy()
                .into_owned(),
            None => existing.root_path.clone(),
        };

        let new_desc = input.description.unwrap_or(existing.description);
        let new_profile = input
            .default_profile_id
            .unwrap_or(existing.default_profile_id);
        if let Some(pid) = &new_profile {
            let prof_exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM permission_profiles WHERE id = ?")
                    .bind(pid)
                    .fetch_optional(self.db.read_pool())
                    .await?;
            if prof_exists.is_none() {
                return Err(CraftoriaError::validation(
                    "INVALID_PERMISSION_PROFILE",
                    format!("permission profile '{pid}' does not exist"),
                ));
            }
        }

        let dup: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM workspaces WHERE id != ? AND (name = ? OR root_path = ?)",
        )
        .bind(workspace_id)
        .bind(&new_name)
        .bind(&new_root)
        .fetch_optional(self.db.read_pool())
        .await?;
        if dup.is_some() {
            return Err(CraftoriaError::conflict(
                "WORKSPACE_CONFLICT",
                "another workspace already uses this name or root_path",
            ));
        }

        let now = now_utc_iso();
        let evt = EventEnvelope::new(
            "workspace.updated",
            "workspace-svc",
            SourceDomain::Agent,
            workspace_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workspace_id": workspace_id,
                "name": new_name,
                "root_path": new_root,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query(
            "UPDATE workspaces SET name = ?, root_path = ?, description = ?, default_profile_id = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&new_name)
        .bind(&new_root)
        .bind(&new_desc)
        .bind(&new_profile)
        .bind(&now)
        .bind(workspace_id)
        .execute(&mut *tx)
        .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workspace.updated".to_string(),
                    target_resource: format!("workspace:{workspace_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "name": new_name,
                        "root_path": new_root,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;
        self.events.publish(evt);

        self.get_workspace(workspace_id).await
    }

    /// Unregister a workspace from SQLite WITHOUT deleting project files on disk (`FR-G1-001`).
    pub async fn delete_workspace(
        &self,
        workspace_id: &str,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let existing = self.get_workspace(workspace_id).await?;
        let evt = EventEnvelope::new(
            "workspace.deleted",
            "workspace-svc",
            SourceDomain::Agent,
            workspace_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "workspace_id": workspace_id,
                "name": existing.name,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .execute(&mut *tx)
            .await?;

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workspace.deleted".to_string(),
                    target_resource: format!("workspace:{workspace_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "name": existing.name,
                        "root_path": existing.root_path,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        // Clean up Craftoria's managed checkpoint snapshots for the unregistered workspace
        // without touching user project files on disk.
        self.checkpoints
            .cleanup_workspace_snapshots(workspace_id)
            .await;
        self.events.publish(evt);
        Ok(())
    }

    pub async fn list_files(
        &self,
        workspace_id: &str,
        rel_path: &str,
        recursive: bool,
        max_entries: usize,
    ) -> Result<Vec<WorkspaceFileEntry>> {
        let ws = self.get_workspace(workspace_id).await?;
        let root = PathBuf::from(&ws.root_path);
        let canonical_root = canonicalize_in_workspace(&root, "", false)?;
        let safe_dir = canonicalize_in_workspace(&root, rel_path, false)?;

        let dir_meta = tokio::fs::metadata(&safe_dir).await.map_err(|e| {
            CraftoriaError::not_found("DIR_NOT_FOUND", format!("cannot access '{rel_path}': {e}"))
        })?;
        if !dir_meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_NOT_DIRECTORY",
                format!("'{rel_path}' is not a directory"),
            ));
        }

        let limit = max_entries.clamp(1, 2000);
        let mut queue = VecDeque::from([safe_dir]);
        let mut items = Vec::new();

        while let Some(current_dir) = queue.pop_front() {
            if items.len() >= limit {
                break;
            }
            let mut rd = tokio::fs::read_dir(&current_dir).await.map_err(|e| {
                CraftoriaError::Internal(format!("failed listing workspace directory: {e}"))
            })?;

            let mut level_entries = Vec::new();
            while let Some(entry) = rd.next_entry().await.map_err(|e| {
                CraftoriaError::Internal(format!("failed reading directory entry: {e}"))
            })? {
                level_entries.push(entry);
            }
            level_entries.sort_by_key(|e| e.file_name());

            for entry in level_entries {
                if items.len() >= limit {
                    break;
                }
                let entry_path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if matches!(
                    name.as_str(),
                    ".craftoria" | "craftoria.db" | "craftoria.db-wal" | "craftoria.db-shm"
                ) || name.starts_with(".craftoria_tmp_")
                {
                    continue;
                }

                let Ok(sym_meta) = tokio::fs::symlink_metadata(&entry_path).await else {
                    continue;
                };
                let is_symlink = sym_meta.file_type().is_symlink();
                if is_symlink {
                    match tokio::fs::canonicalize(&entry_path).await {
                        Ok(target) if target.starts_with(&canonical_root) => {}
                        _ => continue,
                    }
                }

                let effective_meta = if is_symlink {
                    tokio::fs::metadata(&entry_path).await.ok()
                } else {
                    Some(sym_meta)
                };
                let is_dir = effective_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                let size_bytes = effective_meta.as_ref().map(|m| m.len()).unwrap_or(0);
                let rel = entry_path
                    .strip_prefix(&canonical_root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| name.clone());

                items.push(WorkspaceFileEntry {
                    name: name.clone(),
                    path: rel,
                    is_dir,
                    is_symlink,
                    size_bytes,
                });

                if recursive
                    && is_dir
                    && !is_symlink
                    && !matches!(name.as_str(), ".git" | "node_modules")
                {
                    queue.push_back(entry_path);
                }
            }
        }

        Ok(items)
    }

    pub async fn read_file_content(
        &self,
        workspace_id: &str,
        rel_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Result<WorkspaceFileContent> {
        let ws = self.get_workspace(workspace_id).await?;
        let root = PathBuf::from(&ws.root_path);
        let safe_path = canonicalize_in_workspace(&root, rel_path, false)?;

        let meta = tokio::fs::metadata(&safe_path).await.map_err(|e| {
            CraftoriaError::not_found("FILE_NOT_FOUND", format!("cannot access '{rel_path}': {e}"))
        })?;
        if meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!("'{rel_path}' is a directory"),
            ));
        }
        if meta.len() as usize > self.max_file_read_bytes {
            return Err(CraftoriaError::PayloadTooLarge(format!(
                "file '{rel_path}' ({} bytes) exceeds max read limit ({} bytes)",
                meta.len(),
                self.max_file_read_bytes
            )));
        }

        let bytes = tokio::fs::read(&safe_path)
            .await
            .map_err(|e| CraftoriaError::Internal(format!("failed reading '{rel_path}': {e}")))?;
        let content = extract_utf8_text_and_lines(&bytes, rel_path, start_line, end_line)?;
        let sha256 = sha256_hex(&bytes);

        Ok(WorkspaceFileContent {
            path: rel_path.to_string(),
            content,
            size_bytes: bytes.len(),
            sha256,
            start_line,
            end_line,
            truncated: false,
        })
    }

    pub async fn write_file_content(
        &self,
        workspace_id: &str,
        rel_path: &str,
        content: &str,
        expected_sha256: Option<&str>,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<WorkspaceWriteOutcome> {
        let ws = self.get_workspace(workspace_id).await?;
        let root = PathBuf::from(&ws.root_path);
        let canonical_root = canonicalize_in_workspace(&root, "", false)?;
        let safe_path = canonicalize_in_workspace(&root, rel_path, true)?;
        if safe_path == canonical_root {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                "cannot overwrite workspace root directory itself",
            ));
        }
        if safe_path.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!("'{rel_path}' is a directory"),
            ));
        }

        if let Some(exp_sha) = expected_sha256 {
            let current = tokio::fs::read(&safe_path).await.ok();
            let current_sha = current.as_deref().map(sha256_hex);
            if current_sha.as_deref() != Some(exp_sha) {
                return Err(CraftoriaError::conflict(
                    "FILE_CONFLICT",
                    format!("file '{rel_path}' was modified externally since last read"),
                ));
            }
        }

        let norm_rel = safe_path
            .strip_prefix(&canonical_root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| rel_path.to_string());

        let prepared = self
            .checkpoints
            .prepare_checkpoint(
                workspace_id,
                &canonical_root,
                None,
                "api_write",
                std::slice::from_ref(&norm_rel),
                Some(&format!("Write {norm_rel}")),
                correlation_id,
            )
            .await?;

        let bytes = content.as_bytes();
        if let Err(e) = atomic_write_bytes(&safe_path, bytes).await {
            self.checkpoints.abort_prepared_checkpoint(prepared).await;
            return Err(e);
        }

        let ckpt_id = prepared.checkpoint_id.clone();
        self.checkpoints
            .finalize_checkpoint(prepared, &canonical_root)
            .await?;

        let _ = self
            .audit
            .record(AuditEntry {
                actor_type: "user".to_string(),
                actor_id: Some(actor_id.to_string()),
                action: "workspace.file_written".to_string(),
                target_resource: format!("workspace:{workspace_id}:{norm_rel}"),
                outcome: "allow".to_string(),
                metadata: serde_json::json!({
                    "checkpoint_id": ckpt_id,
                    "bytes": bytes.len(),
                }),
                correlation_id: Some(correlation_id.to_string()),
            })
            .await;

        Ok(WorkspaceWriteOutcome {
            path: norm_rel,
            checkpoint_id: ckpt_id,
            bytes: bytes.len(),
            sha256: sha256_hex(bytes),
        })
    }
}

fn validate_workspace_root_path(raw_path: &str, db_path: &Path) -> Result<PathBuf> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            "workspace root_path cannot be empty",
        ));
    }

    let path = Path::new(trimmed);
    let meta = std::fs::metadata(path).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!("workspace root '{trimmed}' does not exist or is inaccessible: {e}"),
        )
    })?;
    if !meta.is_dir() {
        return Err(CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!("workspace root '{trimmed}' is not a directory"),
        ));
    }

    // Verify directory is readable.
    std::fs::read_dir(path).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!("workspace root '{trimmed}' lacks read permission: {e}"),
        )
    })?;

    let canonical_root = std::fs::canonicalize(path).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!("failed to canonicalize workspace root '{trimmed}': {e}"),
        )
    })?;

    // Reject registering filesystem root `/`, sensitive OS directories, or any path overlapping
    // Craftoria's own database/data directory (ancestor, equal, or descendant).
    if canonical_root.parent().is_none() {
        return Err(CraftoriaError::forbidden(
            "INVALID_WORKSPACE_PATH",
            "cannot register filesystem root as a workspace",
        ));
    }
    for forbidden_prefix in ["/etc", "/proc", "/sys", "/dev", "/boot", "/root"] {
        let p = Path::new(forbidden_prefix);
        if canonical_root == p || canonical_root.starts_with(p) {
            return Err(CraftoriaError::forbidden(
                "PROTECTED_PATH_VIOLATION",
                format!(
                    "cannot register protected system path '{}' as a workspace",
                    canonical_root.display()
                ),
            ));
        }
    }
    if let Some(db_parent) = db_path.parent()
        && !db_parent.as_os_str().is_empty()
        && let Ok(canon_db_parent) = std::fs::canonicalize(db_parent)
    {
        if canonical_root == canon_db_parent || canon_db_parent.starts_with(&canonical_root) {
            return Err(CraftoriaError::forbidden(
                "PROTECTED_PATH_VIOLATION",
                "cannot register Craftoria database/data directory or an ancestor of it as a workspace",
            ));
        }
        for managed in [
            "backups",
            "plugins",
            "checkpoints",
            "artifacts",
            "skills",
            ".craftoria",
            "logs",
            "vault",
        ] {
            let managed_path = canon_db_parent.join(managed);
            if canonical_root == managed_path || canonical_root.starts_with(&managed_path) {
                return Err(CraftoriaError::forbidden(
                    "PROTECTED_PATH_VIOLATION",
                    format!(
                        "cannot register Craftoria managed directory '{managed}' as a workspace"
                    ),
                ));
            }
        }
    }

    Ok(canonical_root)
}

fn row_to_workspace(r: sqlx::sqlite::SqliteRow) -> WorkspaceRecord {
    let root_path: String = r.get("root_path");
    let accessible = std::fs::metadata(&root_path)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    WorkspaceRecord {
        id: r.get("id"),
        name: r.get("name"),
        root_path,
        description: r.get("description"),
        default_profile_id: r.get("default_profile_id"),
        accessible,
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}
