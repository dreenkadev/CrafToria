use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::Database;

/// File snippet resolved for `G6` file context references in `A4`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileContextSnippet {
    pub workspace_id: String,
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
}

#[async_trait]
pub trait WorkspacePort: Send + Sync {
    async fn get_workspace_root(&self, workspace_id: &str) -> Result<Option<PathBuf>>;

    async fn read_file_reference(
        &self,
        workspace_id: &str,
        relative_path: &str,
        max_bytes: usize,
    ) -> Result<FileContextSnippet>;
}

#[derive(Debug, Default, Clone)]
pub struct NoopWorkspacePort;

#[async_trait]
impl WorkspacePort for NoopWorkspacePort {
    async fn get_workspace_root(&self, _workspace_id: &str) -> Result<Option<PathBuf>> {
        Ok(None)
    }

    async fn read_file_reference(
        &self,
        _workspace_id: &str,
        _relative_path: &str,
        _max_bytes: usize,
    ) -> Result<FileContextSnippet> {
        Err(CraftoriaError::not_found(
            "WORKSPACE_NOT_FOUND",
            "workspace access is not configured",
        ))
    }
}

/// Authoritative workspace path resolver enforcing `I6` canonical path guard.
#[derive(Clone)]
pub struct SqliteWorkspacePort {
    db: Database,
}

impl SqliteWorkspacePort {
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl WorkspacePort for SqliteWorkspacePort {
    async fn get_workspace_root(&self, workspace_id: &str) -> Result<Option<PathBuf>> {
        let row = sqlx::query("SELECT root_path FROM workspaces WHERE id = ?")
            .bind(workspace_id)
            .fetch_optional(self.db.read_pool())
            .await?;

        Ok(row.map(|r| PathBuf::from(r.get::<String, _>("root_path"))))
    }

    async fn read_file_reference(
        &self,
        workspace_id: &str,
        relative_path: &str,
        max_bytes: usize,
    ) -> Result<FileContextSnippet> {
        let root = self
            .get_workspace_root(workspace_id)
            .await?
            .ok_or_else(|| {
                CraftoriaError::not_found(
                    "WORKSPACE_NOT_FOUND",
                    format!("workspace '{workspace_id}' does not exist"),
                )
            })?;

        let safe_path = canonicalize_in_workspace(&root, relative_path, false)?;
        let bytes = tokio::fs::read(&safe_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CraftoriaError::not_found(
                    "FILE_NOT_FOUND",
                    format!("file not found: {relative_path}"),
                )
            } else {
                CraftoriaError::Internal(format!("failed to read file reference: {e}"))
            }
        })?;

        let truncated = bytes.len() > max_bytes;
        let slice = if truncated {
            &bytes[..max_bytes]
        } else {
            &bytes[..]
        };
        let content = String::from_utf8_lossy(slice).into_owned();

        Ok(FileContextSnippet {
            workspace_id: workspace_id.to_string(),
            relative_path: relative_path.to_string(),
            content,
            truncated,
        })
    }
}
