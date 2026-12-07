use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::error::{CraftoriaError, Result};
use crate::core::ids::new_id;
use crate::storage::Database;

/// Resolve and canonicalize a registered workspace's root directory from SQLite (`G1`, `I6`).
pub async fn resolve_canonical_workspace_root(
    db: &Database,
    workspace_id: &str,
) -> Result<PathBuf> {
    let root_str: String = sqlx::query_scalar("SELECT root_path FROM workspaces WHERE id = ?")
        .bind(workspace_id)
        .fetch_optional(db.read_pool())
        .await?
        .ok_or_else(|| {
            CraftoriaError::not_found(
                "WORKSPACE_NOT_FOUND",
                format!("workspace '{workspace_id}' does not exist"),
            )
        })?;
    std::fs::canonicalize(Path::new(&root_str)).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!("workspace root is inaccessible: {e}"),
        )
    })
}

/// Atomically write `bytes` to `safe_path` using a unique temporary file in the same directory
/// followed by rename (`FR-G2`, `FR-G3`, `SECURITY-ARCHITECTURE` §16).
pub async fn atomic_write_bytes(safe_path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = safe_path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to create parent directories: {e}"))
        })?;
    }

    let tmp_name = format!(
        ".craftoria_tmp_{}_{}",
        safe_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        new_id()
    );
    let tmp_path = safe_path.with_file_name(tmp_name);
    tokio::fs::write(&tmp_path, bytes)
        .await
        .map_err(|e| CraftoriaError::Internal(format!("failed to write temporary file: {e}")))?;

    if let Err(e) = tokio::fs::rename(&tmp_path, safe_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(CraftoriaError::Internal(format!(
            "failed to commit atomic file write: {e}"
        )));
    }
    Ok(())
}

// ============================================================================
// G1 / G2 — Workspaces & Files
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub description: Option<String>,
    pub default_profile_id: Option<String>,
    pub accessible: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWorkspaceInput {
    pub name: String,
    pub root_path: String,
    pub description: Option<String>,
    pub default_profile_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateWorkspaceInput {
    pub name: Option<String>,
    pub root_path: Option<String>,
    pub description: Option<Option<String>>,
    pub default_profile_id: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceFileContent {
    pub path: String,
    pub content: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceWriteOutcome {
    pub path: String,
    pub checkpoint_id: String,
    pub bytes: usize,
    pub sha256: String,
}

// ============================================================================
// G5 — Artifacts
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub storage_path: String,
    pub checksum_sha256: String,
    pub version: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub file_exists: bool,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct CreateArtifactInput {
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub filename: String,
    pub mime_type: Option<String>,
    pub content_bytes: Vec<u8>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub correlation_id: String,
}

#[derive(Debug, Clone)]
pub struct CreateWorkspaceArtifactInput {
    pub workspace_id: String,
    pub rel_path: String,
    pub filename_override: Option<String>,
    pub mime_type: Option<String>,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub correlation_id: String,
}

#[derive(Debug, Clone)]
pub struct ArtifactDownload {
    pub record: ArtifactRecord,
    pub bytes: Vec<u8>,
    pub safe_disposition_filename: String,
}

// ============================================================================
// G7 / G8 — Checkpoints & Rollback
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub workspace_id: String,
    pub operation: String,
    pub summary: Option<String>,
    pub status: String,
    pub snapshot_path: String,
    pub affected_paths: Vec<String>,
    pub manifest_sha256: Option<String>,
    pub rolled_back_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointManifestEntry {
    pub relative_path: String,
    pub existed_before: bool,
    pub pre_sha256: Option<String>,
    pub post_sha256: Option<String>,
    pub blob_rel: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointManifest {
    pub version: u32,
    pub checkpoint_id: String,
    pub workspace_id: String,
    pub task_id: Option<String>,
    pub operation: String,
    pub summary: Option<String>,
    pub created_at: String,
    pub entries: Vec<CheckpointManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackFilePlan {
    pub path: String,
    pub action: String, // "restore" | "remove"
    pub has_external_modification: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackPreview {
    pub checkpoint_id: String,
    pub workspace_id: String,
    pub integrity_valid: bool,
    pub has_external_modifications: bool,
    pub affected_checkpoint_ids: Vec<String>,
    pub files: Vec<RollbackFilePlan>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackOutcome {
    pub checkpoint_id: String,
    pub workspace_id: String,
    pub restored_paths: Vec<String>,
    pub removed_paths: Vec<String>,
    pub rolled_back_checkpoint_ids: Vec<String>,
}

// ============================================================================
// G3 — Patch Management
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchOperation {
    Modify,
    Create,
    Delete,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredPatchHunk {
    pub old_start: Option<usize>,
    pub old_count: Option<usize>,
    pub new_start: Option<usize>,
    pub new_count: Option<usize>,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredFilePatch {
    pub path: String,
    pub old_path: Option<String>,
    pub operation: Option<PatchOperation>,
    pub hunks: Vec<StructuredPatchHunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchFileSummary {
    pub path: String,
    pub operation: PatchOperation,
    pub hunks_count: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
    pub valid: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchPreview {
    pub valid: bool,
    pub total_files: usize,
    pub total_added: usize,
    pub total_removed: usize,
    pub files: Vec<PatchFileSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchApplyOutcome {
    pub checkpoint_id: String,
    pub applied_files: Vec<PatchFileSummary>,
    pub total_added: usize,
    pub total_removed: usize,
}

// ============================================================================
// G4 — Git Integration
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitFileStatusEntry {
    pub path: String,
    pub index_status: String,
    pub worktree_status: String,
    pub conflict: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStatusReport {
    pub is_git_repo: bool,
    pub message: Option<String>,
    pub branch: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub is_clean: bool,
    pub has_conflicts: bool,
    pub staged: Vec<GitFileStatusEntry>,
    pub unstaged: Vec<GitFileStatusEntry>,
    pub untracked: Vec<String>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLogEntry {
    pub hash: String,
    pub short_hash: String,
    pub author_name: String,
    pub author_email: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitBranchInfo {
    pub name: String,
    pub is_current: bool,
    pub commit_short: String,
    pub upstream: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GitPushInput<'a> {
    pub workspace_id: &'a str,
    pub task_id: &'a str,
    pub agent_id: &'a str,
    pub remote: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub force: bool,
    pub set_upstream: bool,
    pub correlation_id: &'a str,
}
