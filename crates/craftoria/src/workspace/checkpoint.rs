use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::{new_id, now_utc_iso};
use crate::core::types::SourceDomain;
use crate::events::{EventBus, EventEnvelope};
use crate::security::audit::{AuditEntry, AuditLogger};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::{Database, insert_outbox_event};
use crate::workspace::models::{
    CheckpointManifest, CheckpointManifestEntry, CheckpointRecord, RollbackFilePlan,
    RollbackOutcome, RollbackPreview, atomic_write_bytes,
};

pub struct PreparedCheckpoint {
    pub checkpoint_id: String,
    pub workspace_id: String,
    pub task_id: Option<String>,
    pub snapshot_dir: PathBuf,
    pub manifest: CheckpointManifest,
    pub correlation_id: String,
}

/// Manages `G7` Automatic Checkpoints and `G8` Rollback with SHA-256 integrity verification,
/// atomic restoration, and post-checkpoint modification detection.
#[derive(Clone)]
pub struct CheckpointService {
    db: Database,
    events: EventBus,
    audit: AuditLogger,
    checkpoints_dir: PathBuf,
    retention_max_per_workspace: Option<usize>,
}

impl CheckpointService {
    pub fn new(
        db: Database,
        events: EventBus,
        audit: AuditLogger,
        checkpoints_dir: PathBuf,
        retention_max_per_workspace: Option<usize>,
    ) -> Self {
        Self {
            db,
            events,
            audit,
            checkpoints_dir,
            retention_max_per_workspace,
        }
    }

    pub fn checkpoints_dir(&self) -> &Path {
        &self.checkpoints_dir
    }

    /// Capture pre-edit snapshots for `relative_paths` inside `workspace_id` BEFORE any disk mutation (`G7`).
    /// If snapshot capture or SQLite persistence fails, returns `Err` so the caller aborts the write.
    pub async fn prepare_checkpoint(
        &self,
        workspace_id: &str,
        workspace_root: &Path,
        task_id: Option<&str>,
        operation: &str,
        relative_paths: &[String],
        summary: Option<&str>,
        correlation_id: &str,
    ) -> Result<PreparedCheckpoint> {
        let canonical_root = std::fs::canonicalize(workspace_root).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_WORKSPACE_PATH",
                format!("cannot resolve workspace root: {e}"),
            )
        })?;

        // Verify workspace exists in SQLite (`I6`).
        let ws_row: Option<(String,)> =
            sqlx::query_as("SELECT root_path FROM workspaces WHERE id = ?")
                .bind(workspace_id)
                .fetch_optional(self.db.read_pool())
                .await?;
        let Some((db_root_str,)) = ws_row else {
            return Err(CraftoriaError::not_found(
                "WORKSPACE_NOT_FOUND",
                format!("workspace '{workspace_id}' does not exist"),
            ));
        };
        let db_canon = std::fs::canonicalize(Path::new(&db_root_str)).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_WORKSPACE_PATH",
                format!("stored workspace root cannot be resolved: {e}"),
            )
        })?;
        if db_canon != canonical_root {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                "workspace root mismatch during checkpoint creation",
            ));
        }

        let checkpoint_id = format!("chk_{}", new_id());
        let now = now_utc_iso();
        let ws_ckpts_dir = self.checkpoints_dir.join(workspace_id);
        let stage_dir = ws_ckpts_dir.join(format!("{checkpoint_id}.tmp"));
        let blobs_dir = stage_dir.join("blobs");
        let final_dir = ws_ckpts_dir.join(&checkpoint_id);

        tokio::fs::create_dir_all(&blobs_dir).await.map_err(|e| {
            CraftoriaError::Storage(format!("failed to create checkpoint staging dir: {e}"))
        })?;

        let cleanup_stage = |dir: &Path| {
            let _ = std::fs::remove_dir_all(dir);
        };

        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut affected_paths = Vec::new();
        let mut blob_idx = 0usize;

        for raw_rel in relative_paths {
            let safe = match canonicalize_in_workspace(&canonical_root, raw_rel, true) {
                Ok(p) => p,
                Err(e) => {
                    cleanup_stage(&stage_dir);
                    return Err(e);
                }
            };
            if safe == canonical_root {
                cleanup_stage(&stage_dir);
                return Err(CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    "cannot checkpoint workspace root directory directly",
                ));
            }

            let rel_norm = match safe.strip_prefix(&canonical_root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => {
                    cleanup_stage(&stage_dir);
                    return Err(CraftoriaError::forbidden(
                        "WORKSPACE_BOUNDARY_VIOLATION",
                        "checkpoint target escaped workspace root",
                    ));
                }
            };
            if !seen.insert(rel_norm.clone()) {
                continue;
            }

            match tokio::fs::symlink_metadata(&safe).await {
                Ok(meta) => {
                    if meta.is_dir() {
                        // Capture all regular files inside directory (e.g., move_file on a directory)
                        let mut stack = vec![safe.clone()];
                        while let Some(dir) = stack.pop() {
                            let mut rd = match tokio::fs::read_dir(&dir).await {
                                Ok(r) => r,
                                Err(e) => {
                                    cleanup_stage(&stage_dir);
                                    return Err(CraftoriaError::Storage(format!(
                                        "failed reading directory for checkpoint: {e}"
                                    )));
                                }
                            };
                            while let Ok(Some(child)) = rd.next_entry().await {
                                let cpath = child.path();
                                let Ok(cmeta) = tokio::fs::symlink_metadata(&cpath).await else {
                                    continue;
                                };
                                if cmeta.file_type().is_symlink() {
                                    let Ok(real) = tokio::fs::canonicalize(&cpath).await else {
                                        continue;
                                    };
                                    if !real.starts_with(&canonical_root) {
                                        continue;
                                    }
                                }
                                if cmeta.is_dir() {
                                    stack.push(cpath);
                                } else if cmeta.is_file() {
                                    let sub_rel = cpath
                                        .strip_prefix(&canonical_root)
                                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                                        .unwrap_or_default();
                                    if sub_rel.is_empty() || !seen.insert(sub_rel.clone()) {
                                        continue;
                                    }
                                    let entry = snapshot_existing_file(
                                        &cpath,
                                        &sub_rel,
                                        &blobs_dir,
                                        &mut blob_idx,
                                    )
                                    .await
                                    .inspect_err(|_| cleanup_stage(&stage_dir))?;
                                    affected_paths.push(sub_rel);
                                    entries.push(entry);
                                }
                            }
                        }
                    } else {
                        let entry =
                            snapshot_existing_file(&safe, &rel_norm, &blobs_dir, &mut blob_idx)
                                .await
                                .inspect_err(|_| cleanup_stage(&stage_dir))?;
                        affected_paths.push(rel_norm);
                        entries.push(entry);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    affected_paths.push(rel_norm.clone());
                    entries.push(CheckpointManifestEntry {
                        relative_path: rel_norm,
                        existed_before: false,
                        pre_sha256: None,
                        post_sha256: None,
                        blob_rel: None,
                        size_bytes: 0,
                    });
                }
                Err(e) => {
                    cleanup_stage(&stage_dir);
                    return Err(CraftoriaError::Storage(format!(
                        "failed to inspect target '{raw_rel}' for checkpoint: {e}"
                    )));
                }
            }
        }

        let manifest = CheckpointManifest {
            version: 1,
            checkpoint_id: checkpoint_id.clone(),
            workspace_id: workspace_id.to_string(),
            task_id: task_id.map(str::to_string),
            operation: operation.to_string(),
            summary: summary.map(str::to_string),
            created_at: now.clone(),
            entries,
        };

        let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| {
            cleanup_stage(&stage_dir);
            CraftoriaError::Internal(format!("serialize checkpoint manifest: {e}"))
        })?;
        let manifest_sha = sha256_hex(&manifest_bytes);

        if let Err(e) = tokio::fs::write(stage_dir.join("manifest.json"), &manifest_bytes).await {
            cleanup_stage(&stage_dir);
            return Err(CraftoriaError::Storage(format!(
                "failed to write checkpoint manifest: {e}"
            )));
        }

        if let Err(e) = tokio::fs::rename(&stage_dir, &final_dir).await {
            cleanup_stage(&stage_dir);
            return Err(CraftoriaError::Storage(format!(
                "failed to commit checkpoint directory: {e}"
            )));
        }

        let snapshot_path_str = final_dir.to_string_lossy().into_owned();
        let affected_json =
            serde_json::to_string(&affected_paths).unwrap_or_else(|_| "[]".to_string());

        let evt = EventEnvelope::new(
            "workspace.checkpoint_created",
            "workspace-svc",
            SourceDomain::Agent,
            checkpoint_id.clone(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "checkpoint_id": checkpoint_id,
                "workspace_id": workspace_id,
                "task_id": task_id,
                "operation": operation,
                "affected_paths": affected_paths,
            }),
        );

        let write_res: Result<()> = async {
            let mut tx = self.db.begin_write().await?;
            sqlx::query(
                r#"
                INSERT INTO checkpoints (
                    id, task_id, workspace_id, snapshot_path, affected_paths_json,
                    operation, summary, status, manifest_sha256, created_at
                ) VALUES (
                    ?, (SELECT id FROM tasks WHERE id = ?), ?, ?, ?, ?, ?, 'active', ?, ?
                )
                "#,
            )
            .bind(&checkpoint_id)
            .bind(task_id.unwrap_or(""))
            .bind(workspace_id)
            .bind(&snapshot_path_str)
            .bind(&affected_json)
            .bind(operation)
            .bind(summary)
            .bind(&manifest_sha)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            if let Some(tid) = task_id {
                let task_exists: Option<(String,)> =
                    sqlx::query_as("SELECT id FROM tasks WHERE id = ?")
                        .bind(tid)
                        .fetch_optional(&mut *tx)
                        .await?;
                if task_exists.is_some() {
                    let next_seq: (i64,) = sqlx::query_as(
                        "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
                    )
                    .bind(tid)
                    .fetch_one(&mut *tx)
                    .await?;
                    sqlx::query(
                        r#"
                        INSERT INTO task_events (
                            id, task_id, seq_no, event_type, payload_json, correlation_id, created_at
                        ) VALUES (?, ?, ?, 'workspace.checkpoint_created', ?, ?, ?)
                        "#,
                    )
                    .bind(format!("te_{}", new_id()))
                    .bind(tid)
                    .bind(next_seq.0)
                    .bind(
                        serde_json::json!({
                            "checkpoint_id": checkpoint_id,
                            "workspace_id": workspace_id,
                            "operation": operation,
                            "affected_paths": affected_paths,
                        })
                        .to_string(),
                    )
                    .bind(correlation_id)
                    .bind(&now)
                    .execute(&mut *tx)
                    .await?;
                }
            }

            insert_outbox_event(&mut tx, &evt).await?;
            tx.commit().await?;
            Ok(())
        }
        .await;

        if let Err(e) = write_res {
            let _ = tokio::fs::remove_dir_all(&final_dir).await;
            return Err(e);
        }

        self.events.publish(evt);

        // Apply optional retention policy ONLY when explicitly configured (`OPEN DECISION` in G7).
        if let Some(max_keep) = self.retention_max_per_workspace
            && max_keep > 0
        {
            let _ = self
                .prune_excess_for_workspace(workspace_id, max_keep)
                .await;
        }

        Ok(PreparedCheckpoint {
            checkpoint_id,
            workspace_id: workspace_id.to_string(),
            task_id: task_id.map(str::to_string),
            snapshot_dir: final_dir,
            manifest,
            correlation_id: correlation_id.to_string(),
        })
    }

    /// Record post-edit hashes on the checkpoint manifest so `G8` can accurately detect
    /// external manual edits performed after the checkpointed operation.
    pub async fn finalize_checkpoint(
        &self,
        mut prepared: PreparedCheckpoint,
        workspace_root: &Path,
    ) -> Result<()> {
        let canonical_root = std::fs::canonicalize(workspace_root).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_WORKSPACE_PATH",
                format!("cannot resolve workspace root: {e}"),
            )
        })?;

        for entry in &mut prepared.manifest.entries {
            if let Ok(safe) = canonicalize_in_workspace(&canonical_root, &entry.relative_path, true)
                && let Ok(bytes) = tokio::fs::read(&safe).await
            {
                entry.post_sha256 = Some(sha256_hex(&bytes));
            } else {
                entry.post_sha256 = None;
            }
        }

        let manifest_bytes = serde_json::to_vec_pretty(&prepared.manifest)
            .map_err(|e| CraftoriaError::Internal(format!("serialize finalized manifest: {e}")))?;
        let manifest_sha = sha256_hex(&manifest_bytes);
        atomic_write_bytes(
            &prepared.snapshot_dir.join("manifest.json"),
            &manifest_bytes,
        )
        .await?;

        let mut tx = self.db.begin_write().await?;
        sqlx::query("UPDATE checkpoints SET manifest_sha256 = ? WHERE id = ?")
            .bind(&manifest_sha)
            .bind(&prepared.checkpoint_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        Ok(())
    }

    /// Clean up an unused prepared checkpoint when the downstream write never occurred (e.g., validation error).
    pub async fn abort_prepared_checkpoint(&self, prepared: PreparedCheckpoint) {
        if let Ok(mut tx) = self.db.begin_write().await {
            let _ = sqlx::query("DELETE FROM checkpoints WHERE id = ?")
                .bind(&prepared.checkpoint_id)
                .execute(&mut *tx)
                .await;
            let _ = tx.commit().await;
        }
        let _ = tokio::fs::remove_dir_all(&prepared.snapshot_dir).await;
    }

    pub async fn list_for_workspace(
        &self,
        workspace_id: &str,
        limit: usize,
    ) -> Result<Vec<CheckpointRecord>> {
        let ws_exists: Option<(String,)> = sqlx::query_as("SELECT id FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_optional(self.db.read_pool())
            .await?;
        if ws_exists.is_none() {
            return Err(CraftoriaError::not_found(
                "WORKSPACE_NOT_FOUND",
                format!("workspace '{workspace_id}' not found"),
            ));
        }

        let cap = limit.clamp(1, 200) as i64;
        let rows = sqlx::query(
            r#"
            SELECT id, task_id, workspace_id, operation, summary, status,
                   snapshot_path, affected_paths_json, manifest_sha256, rolled_back_at, created_at
            FROM checkpoints
            WHERE workspace_id = ?
            ORDER BY created_at DESC, id DESC
            LIMIT ?
            "#,
        )
        .bind(workspace_id)
        .bind(cap)
        .fetch_all(self.db.read_pool())
        .await?;

        Ok(rows.into_iter().map(row_to_checkpoint).collect())
    }

    pub async fn get_checkpoint(&self, checkpoint_id: &str) -> Result<CheckpointRecord> {
        let row = sqlx::query(
            r#"
            SELECT id, task_id, workspace_id, operation, summary, status,
                   snapshot_path, affected_paths_json, manifest_sha256, rolled_back_at, created_at
            FROM checkpoints
            WHERE id = ?
            "#,
        )
        .bind(checkpoint_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "CHECKPOINT_NOT_FOUND",
                format!("checkpoint '{checkpoint_id}' not found"),
            )
        })?;
        Ok(row_to_checkpoint(row))
    }

    /// Preview affected files and check checkpoint integrity + post-checkpoint modifications (`G8`).
    pub async fn preview_rollback(&self, checkpoint_id: &str) -> Result<RollbackPreview> {
        let plan = self.build_rollback_plan(checkpoint_id).await?;
        Ok(plan.preview)
    }

    /// Atomically restore workspace files to the exact pre-edit state captured by `checkpoint_id` (`G8`).
    pub async fn rollback(
        &self,
        checkpoint_id: &str,
        force: bool,
        actor_id: &str,
        correlation_id: &str,
    ) -> Result<RollbackOutcome> {
        let plan = self.build_rollback_plan(checkpoint_id).await?;
        if !plan.preview.integrity_valid {
            // Persist corrupted status so future inspections and UI reflect the verified failure.
            if let Ok(mut tx) = self.db.begin_write().await {
                let _ = sqlx::query("UPDATE checkpoints SET status = 'corrupted' WHERE id = ?")
                    .bind(checkpoint_id)
                    .execute(&mut *tx)
                    .await;
                let _ = tx.commit().await;
            }
            return Err(CraftoriaError::conflict(
                "CHECKPOINT_CORRUPTED",
                "checkpoint snapshot data is missing or failed SHA-256 integrity verification",
            ));
        }

        if plan.preview.has_external_modifications && !force {
            return Err(CraftoriaError::conflict(
                "POST_CHECKPOINT_MODIFICATIONS_EXIST",
                "one or more files were modified externally after the checkpoint; pass force=true to overwrite",
            ));
        }

        // Capture pre-rollback state in memory so if any OS I/O step fails mid-apply,
        // we immediately revert every touched file to prevent partial restoration (`G8`).
        let mut recovery_snapshots: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        for op in &plan.ops {
            let safe_path =
                canonicalize_in_workspace(&plan.canonical_root, &op.relative_path, true)?;
            let prev = match tokio::fs::read(&safe_path).await {
                Ok(b) => Some(b),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(CraftoriaError::Storage(format!(
                        "failed reading '{}' before rollback: {e}",
                        op.relative_path
                    )));
                }
            };
            recovery_snapshots.push((safe_path, prev));
        }

        let mut restored_paths = Vec::new();
        let mut removed_paths = Vec::new();
        let mut applied_count = 0usize;

        let apply_res: Result<()> = async {
            for op in &plan.ops {
                let safe_path =
                    canonicalize_in_workspace(&plan.canonical_root, &op.relative_path, true)?;
                match &op.target_bytes {
                    Some(bytes) => {
                        atomic_write_bytes(&safe_path, bytes).await?;
                        restored_paths.push(op.relative_path.clone());
                    }
                    None => {
                        match tokio::fs::remove_file(&safe_path).await {
                            Ok(()) => {
                                remove_empty_parent_dirs(&plan.canonical_root, safe_path.parent());
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => {
                                return Err(CraftoriaError::Storage(format!(
                                    "failed removing post-checkpoint file '{}': {e}",
                                    op.relative_path
                                )));
                            }
                        }
                        removed_paths.push(op.relative_path.clone());
                    }
                }
                applied_count += 1;
            }
            Ok(())
        }
        .await;

        if let Err(err) = apply_res {
            for (path, prev_bytes) in recovery_snapshots.into_iter().take(applied_count).rev() {
                match prev_bytes {
                    Some(bytes) => {
                        let _ = atomic_write_bytes(&path, &bytes).await;
                    }
                    None => {
                        let _ = tokio::fs::remove_file(&path).await;
                    }
                }
            }
            return Err(err);
        }

        let now = now_utc_iso();
        let evt = EventEnvelope::new(
            "workspace.rollback_completed",
            "workspace-svc",
            SourceDomain::Agent,
            checkpoint_id.to_string(),
            correlation_id.to_string(),
            None,
            serde_json::json!({
                "checkpoint_id": checkpoint_id,
                "workspace_id": plan.preview.workspace_id,
                "restored_paths": restored_paths,
                "removed_paths": removed_paths,
                "rolled_back_checkpoint_ids": plan.preview.affected_checkpoint_ids,
            }),
        );

        let mut tx = self.db.begin_write().await?;
        for cid in &plan.preview.affected_checkpoint_ids {
            sqlx::query(
                "UPDATE checkpoints SET status = 'rolled_back', rolled_back_at = ? WHERE id = ?",
            )
            .bind(&now)
            .bind(cid)
            .execute(&mut *tx)
            .await?;
        }

        if let Some(tid) = &plan.target_task_id {
            let task_exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM tasks WHERE id = ?")
                    .bind(tid)
                    .fetch_optional(&mut *tx)
                    .await?;
            if task_exists.is_some() {
                let next_seq: (i64,) = sqlx::query_as(
                    "SELECT COALESCE(MAX(seq_no), -1) + 1 FROM task_events WHERE task_id = ?",
                )
                .bind(tid)
                .fetch_one(&mut *tx)
                .await?;
                sqlx::query(
                    r#"
                    INSERT INTO task_events (
                        id, task_id, seq_no, event_type, payload_json, correlation_id, created_at
                    ) VALUES (?, ?, ?, 'workspace.rollback_completed', ?, ?, ?)
                    "#,
                )
                .bind(format!("te_{}", new_id()))
                .bind(tid)
                .bind(next_seq.0)
                .bind(
                    serde_json::json!({
                        "checkpoint_id": checkpoint_id,
                        "restored_paths": restored_paths,
                        "removed_paths": removed_paths,
                    })
                    .to_string(),
                )
                .bind(correlation_id)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
            }
        }

        self.audit
            .record_in_tx(
                &mut tx,
                AuditEntry {
                    actor_type: "user".to_string(),
                    actor_id: Some(actor_id.to_string()),
                    action: "workspace.rollback".to_string(),
                    target_resource: format!("checkpoint:{checkpoint_id}"),
                    outcome: "allow".to_string(),
                    metadata: serde_json::json!({
                        "workspace_id": plan.preview.workspace_id,
                        "force": force,
                        "restored_paths": restored_paths,
                        "removed_paths": removed_paths,
                    }),
                    correlation_id: Some(correlation_id.to_string()),
                },
            )
            .await?;

        insert_outbox_event(&mut tx, &evt).await?;
        tx.commit().await?;

        self.events.publish(evt);

        Ok(RollbackOutcome {
            checkpoint_id: checkpoint_id.to_string(),
            workspace_id: plan.preview.workspace_id,
            restored_paths,
            removed_paths,
            rolled_back_checkpoint_ids: plan.preview.affected_checkpoint_ids,
        })
    }

    async fn build_rollback_plan(&self, checkpoint_id: &str) -> Result<PreparedRollbackPlan> {
        let target_row = sqlx::query(
            r#"
            SELECT id, task_id, workspace_id, snapshot_path, status, manifest_sha256, created_at
            FROM checkpoints WHERE id = ?
            "#,
        )
        .bind(checkpoint_id)
        .fetch_optional(self.db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "CHECKPOINT_NOT_FOUND",
                format!("checkpoint '{checkpoint_id}' not found"),
            )
        })?;

        let target_created_at: String = target_row.get("created_at");
        let target_id: String = target_row.get("id");
        let workspace_id: String = target_row.get("workspace_id");
        let target_task_id: Option<String> = target_row.get("task_id");

        let ws_root_str: String =
            sqlx::query_scalar("SELECT root_path FROM workspaces WHERE id = ?")
                .bind(&workspace_id)
                .fetch_optional(self.db.read_pool())
                .await?
                .ok_or_else(|| {
                    CraftoriaError::not_found(
                        "WORKSPACE_NOT_FOUND",
                        format!("workspace '{workspace_id}' not found"),
                    )
                })?;
        let canonical_root = std::fs::canonicalize(Path::new(&ws_root_str)).map_err(|e| {
            CraftoriaError::validation(
                "INVALID_WORKSPACE_PATH",
                format!("workspace root cannot be resolved: {e}"),
            )
        })?;

        // Collect the target checkpoint and any subsequent active checkpoints in the same workspace
        // so rolling back to an earlier checkpoint also reverts files modified or created after it.
        // Order by `(created_at, id)` instead of implicit SQLite `rowid` so ordering survives `VACUUM INTO` (`F-18`).
        let chain_rows = sqlx::query(
            r#"
            SELECT id, snapshot_path, status, manifest_sha256
            FROM checkpoints
            WHERE workspace_id = ?
              AND (created_at > ? OR (created_at = ? AND id >= ?))
              AND (id = ? OR status = 'active')
            ORDER BY created_at ASC, id ASC
            "#,
        )
        .bind(&workspace_id)
        .bind(&target_created_at)
        .bind(&target_created_at)
        .bind(&target_id)
        .bind(checkpoint_id)
        .fetch_all(self.db.read_pool())
        .await?;

        let canon_ckpts_root = std::fs::canonicalize(&self.checkpoints_dir).ok();

        let mut affected_checkpoint_ids = Vec::new();
        // Map: rel_path -> (earliest_pre_bytes, latest_expected_post_sha)
        let mut desired_by_path: BTreeMap<String, (Option<Vec<u8>>, Option<String>)> =
            BTreeMap::new();
        let mut integrity_valid = true;

        for row in chain_rows {
            let cid: String = row.get("id");
            let snap_path_str: String = row.get("snapshot_path");
            let expected_manifest_sha: Option<String> = row.get("manifest_sha256");
            affected_checkpoint_ids.push(cid.clone());

            let snap_dir = PathBuf::from(&snap_path_str);
            let Ok(canon_snap) = std::fs::canonicalize(&snap_dir) else {
                integrity_valid = false;
                break;
            };
            if let Some(root_ck) = &canon_ckpts_root
                && !canon_snap.starts_with(root_ck)
            {
                integrity_valid = false;
                break;
            }

            let manifest_file = canon_snap.join("manifest.json");
            let Ok(manifest_bytes) = tokio::fs::read(&manifest_file).await else {
                integrity_valid = false;
                break;
            };
            if let Some(exp_sha) = &expected_manifest_sha
                && sha256_hex(&manifest_bytes) != *exp_sha
            {
                integrity_valid = false;
                break;
            }
            let Ok(manifest) = serde_json::from_slice::<CheckpointManifest>(&manifest_bytes) else {
                integrity_valid = false;
                break;
            };

            for entry in manifest.entries {
                // Verify workspace boundary (`I6`) for every affected path.
                let _ = canonicalize_in_workspace(&canonical_root, &entry.relative_path, true)?;

                let pre_bytes = if entry.existed_before {
                    let Some(blob_rel) = &entry.blob_rel else {
                        integrity_valid = false;
                        break;
                    };
                    let Ok(blob_path) = canonicalize_in_workspace(&canon_snap, blob_rel, false)
                    else {
                        integrity_valid = false;
                        break;
                    };
                    let Ok(bytes) = tokio::fs::read(&blob_path).await else {
                        integrity_valid = false;
                        break;
                    };
                    if let Some(exp_pre) = &entry.pre_sha256
                        && sha256_hex(&bytes) != *exp_pre
                    {
                        integrity_valid = false;
                        break;
                    }
                    Some(bytes)
                } else {
                    None
                };

                desired_by_path
                    .entry(entry.relative_path)
                    .and_modify(|(_, latest_post)| {
                        *latest_post = entry.post_sha256.clone();
                    })
                    .or_insert((pre_bytes, entry.post_sha256));
            }
            if !integrity_valid {
                break;
            }
        }

        let mut ops = Vec::new();
        let mut plan_files = Vec::new();
        let mut has_external_modifications = false;

        if integrity_valid {
            for (rel_path, (target_bytes, expected_post_sha)) in desired_by_path {
                let safe_path = canonicalize_in_workspace(&canonical_root, &rel_path, true)?;
                let current_sha = match tokio::fs::read(&safe_path).await {
                    Ok(bytes) => Some(sha256_hex(&bytes)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => {
                        return Err(CraftoriaError::Storage(format!(
                            "failed inspecting '{rel_path}': {e}"
                        )));
                    }
                };
                let target_sha = target_bytes.as_deref().map(sha256_hex);

                // External modification detected when current disk state matches neither
                // the expected post-checkpoint hash nor the target pre-checkpoint hash.
                let has_ext = current_sha != expected_post_sha && current_sha != target_sha;
                if has_ext {
                    has_external_modifications = true;
                }

                let action = if target_bytes.is_some() {
                    "restore"
                } else {
                    "remove"
                };
                plan_files.push(RollbackFilePlan {
                    path: rel_path.clone(),
                    action: action.to_string(),
                    has_external_modification: has_ext,
                });
                ops.push(PlannedRollbackOp {
                    relative_path: rel_path,
                    target_bytes,
                });
            }
        }

        Ok(PreparedRollbackPlan {
            canonical_root,
            target_task_id,
            preview: RollbackPreview {
                checkpoint_id: checkpoint_id.to_string(),
                workspace_id,
                integrity_valid,
                has_external_modifications,
                affected_checkpoint_ids,
                files: plan_files,
            },
            ops,
        })
    }

    pub async fn cleanup_workspace_snapshots(&self, workspace_id: &str) {
        let dir = self.checkpoints_dir.join(workspace_id);
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    async fn prune_excess_for_workspace(&self, workspace_id: &str, max_keep: usize) -> Result<()> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            r#"
            SELECT id, snapshot_path
            FROM checkpoints
            WHERE workspace_id = ?
            ORDER BY rowid DESC
            LIMIT -1 OFFSET ?
            "#,
        )
        .bind(workspace_id)
        .bind(max_keep as i64)
        .fetch_all(self.db.read_pool())
        .await?;

        if rows.is_empty() {
            return Ok(());
        }

        let mut tx = self.db.begin_write().await?;
        for (cid, _) in &rows {
            sqlx::query("DELETE FROM checkpoints WHERE id = ?")
                .bind(cid)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;

        for (_, snap_path) in rows {
            let _ = tokio::fs::remove_dir_all(PathBuf::from(snap_path)).await;
        }
        Ok(())
    }
}

struct PlannedRollbackOp {
    relative_path: String,
    target_bytes: Option<Vec<u8>>,
}

struct PreparedRollbackPlan {
    canonical_root: PathBuf,
    target_task_id: Option<String>,
    preview: RollbackPreview,
    ops: Vec<PlannedRollbackOp>,
}

async fn snapshot_existing_file(
    file_path: &Path,
    rel_norm: &str,
    blobs_dir: &Path,
    blob_idx: &mut usize,
) -> Result<CheckpointManifestEntry> {
    let bytes = tokio::fs::read(file_path).await.map_err(|e| {
        CraftoriaError::Storage(format!(
            "failed reading '{rel_norm}' for pre-edit checkpoint: {e}"
        ))
    })?;
    let pre_sha = sha256_hex(&bytes);
    let idx = *blob_idx;
    *blob_idx += 1;
    let blob_rel = format!("blobs/{idx}.bin");
    let blob_abs = blobs_dir.join(format!("{idx}.bin"));
    tokio::fs::write(&blob_abs, &bytes).await.map_err(|e| {
        CraftoriaError::Storage(format!(
            "failed writing checkpoint blob for '{rel_norm}': {e}"
        ))
    })?;

    Ok(CheckpointManifestEntry {
        relative_path: rel_norm.to_string(),
        existed_before: true,
        pre_sha256: Some(pre_sha),
        post_sha256: None,
        blob_rel: Some(blob_rel),
        size_bytes: bytes.len() as u64,
    })
}

fn remove_empty_parent_dirs(canonical_root: &Path, mut dir: Option<&Path>) {
    while let Some(cur) = dir {
        if cur == canonical_root || !cur.starts_with(canonical_root) {
            break;
        }
        match std::fs::remove_dir(cur) {
            Ok(()) => dir = cur.parent(),
            Err(_) => break,
        }
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn row_to_checkpoint(r: sqlx::sqlite::SqliteRow) -> CheckpointRecord {
    let affected_str: String = r.get("affected_paths_json");
    let affected_paths: Vec<String> = serde_json::from_str(&affected_str).unwrap_or_default();
    CheckpointRecord {
        id: r.get("id"),
        task_id: r.get("task_id"),
        workspace_id: r.get("workspace_id"),
        operation: r.get("operation"),
        summary: r.get("summary"),
        status: r.get("status"),
        snapshot_path: r.get("snapshot_path"),
        affected_paths,
        manifest_sha256: r.get("manifest_sha256"),
        rolled_back_at: r.get("rolled_back_at"),
        created_at: r.get("created_at"),
    }
}
