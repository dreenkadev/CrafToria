use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use regex::RegexBuilder;
use serde::Deserialize;

use crate::contracts::extract_utf8_text_and_lines;
use crate::core::error::{CraftoriaError, Result};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput, ToolRegistry};
use crate::workspace::{CheckpointService, atomic_write_bytes};

const MAX_READ_BYTES: usize = 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub fn register_filesystem_tools(registry: &ToolRegistry) {
    register_filesystem_tools_with_checkpoints(registry, None);
}

pub fn register_filesystem_tools_with_checkpoints(
    registry: &ToolRegistry,
    checkpoints: Option<CheckpointService>,
) {
    registry.register_handler(Arc::new(ReadFileTool));
    registry.register_handler(Arc::new(ListDirTool));
    registry.register_handler(Arc::new(WriteFileTool {
        checkpoints: checkpoints.clone(),
    }));
    registry.register_handler(Arc::new(EditFileTool {
        checkpoints: checkpoints.clone(),
    }));
    registry.register_handler(Arc::new(SearchFilesTool));
    registry.register_handler(Arc::new(MoveFileTool {
        checkpoints: checkpoints.clone(),
    }));
    registry.register_handler(Arc::new(DeleteFileTool { checkpoints }));
}

pub(crate) fn require_workspace_root(ctx: &ToolContext) -> Result<&Path> {
    ctx.workspace_root.as_deref().ok_or_else(|| {
        CraftoriaError::forbidden(
            "NO_WORKSPACE_ASSIGNED",
            "filesystem tool requires an assigned workspace",
        )
    })
}

fn cap_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

fn to_workspace_rel(canonical_root: &Path, path: &Path) -> String {
    match path.strip_prefix(canonical_root) {
        Ok(rel) => {
            let s = rel.to_string_lossy().replace('\\', "/");
            if s.is_empty() { ".".to_string() } else { s }
        }
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn is_skipped_search_dir(name: &str) -> bool {
    matches!(name, ".git" | "node_modules")
}

fn is_protected_db_file(name: &str) -> bool {
    matches!(
        name,
        "craftoria.db" | "craftoria.db-wal" | "craftoria.db-shm"
    )
}

// ============================================================================
// read_file
// ============================================================================

pub struct ReadFileTool;

#[derive(Deserialize)]
struct ReadFileArgs {
    path: String,
    #[serde(default = "default_read_bytes")]
    max_bytes: usize,
    start_line: Option<usize>,
    end_line: Option<usize>,
}

fn default_read_bytes() -> usize {
    256 * 1024
}

#[async_trait]
impl ToolHandler for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ReadFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, false)?;

        let meta = tokio::fs::metadata(&safe_path).await.map_err(|e| {
            CraftoriaError::validation(
                "FILE_NOT_FOUND",
                format!("cannot access '{}': {e}", parsed.path),
            )
        })?;
        if meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!("'{}' is a directory; use list_dir instead", parsed.path),
            ));
        }
        const MAX_FILE_READ_TOOL_DISK_BYTES: u64 = 16 * 1024 * 1024;
        if meta.len() > MAX_FILE_READ_TOOL_DISK_BYTES {
            return Err(CraftoriaError::PayloadTooLarge(format!(
                "file '{}' ({} bytes) exceeds 16 MiB file_read safety limit",
                parsed.path,
                meta.len()
            )));
        }

        let bytes = tokio::fs::read(&safe_path).await.map_err(|e| {
            CraftoriaError::Internal(format!("failed to read file '{}': {e}", parsed.path))
        })?;
        let text =
            extract_utf8_text_and_lines(&bytes, &parsed.path, parsed.start_line, parsed.end_line)?;
        let cap = parsed.max_bytes.clamp(1, MAX_READ_BYTES);
        Ok(ToolHandlerOutput::text(
            cap_utf8_bytes(&text, cap).to_string(),
        ))
    }
}

// ============================================================================
// list_dir
// ============================================================================

pub struct ListDirTool;

#[derive(Deserialize)]
struct ListDirArgs {
    #[serde(default)]
    path: String,
    #[serde(default)]
    recursive: bool,
    #[serde(default = "default_max_list_entries")]
    max_entries: usize,
}

fn default_max_list_entries() -> usize {
    500
}

#[async_trait]
impl ToolHandler for ListDirTool {
    fn name(&self) -> &str {
        "list_dir"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: ListDirArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let safe_dir = canonicalize_in_workspace(root, &parsed.path, false)?;

        let dir_meta = tokio::fs::metadata(&safe_dir).await.map_err(|e| {
            CraftoriaError::validation(
                "DIR_NOT_FOUND",
                format!("cannot access '{}': {e}", parsed.path),
            )
        })?;
        if !dir_meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_NOT_DIRECTORY",
                format!("'{}' is not a directory", parsed.path),
            ));
        }

        let limit = parsed.max_entries.clamp(1, 2000);
        let mut queue = VecDeque::from([safe_dir]);
        let mut items = Vec::new();

        while let Some(current_dir) = queue.pop_front() {
            if items.len() >= limit {
                break;
            }
            let mut rd = tokio::fs::read_dir(&current_dir)
                .await
                .map_err(|e| CraftoriaError::Internal(format!("failed to list directory: {e}")))?;

            let mut level_entries = Vec::new();
            while let Some(entry) = rd
                .next_entry()
                .await
                .map_err(|e| CraftoriaError::Internal(format!("failed to read dir entry: {e}")))?
            {
                level_entries.push(entry);
            }
            level_entries.sort_by_key(|e| e.file_name());

            for entry in level_entries {
                if items.len() >= limit {
                    break;
                }
                let entry_path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_protected_db_file(&name)
                    || name.starts_with(".craftoria_tmp_")
                    || crate::security::path_guard::is_protected_path(&entry_path, &canonical_root)
                {
                    continue;
                }

                let sym_meta = match tokio::fs::symlink_metadata(&entry_path).await {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let is_symlink = sym_meta.file_type().is_symlink();
                if is_symlink {
                    // Verify symlink target does not point outside workspace; never traverse external targets.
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
                let rel_path = to_workspace_rel(&canonical_root, &entry_path);

                items.push(serde_json::json!({
                    "name": name,
                    "path": rel_path,
                    "is_dir": is_dir,
                    "is_symlink": is_symlink,
                    "size_bytes": size_bytes,
                }));

                if parsed.recursive && is_dir && !is_symlink && !is_skipped_search_dir(&name) {
                    queue.push_back(entry_path);
                }
            }
        }

        Ok(ToolHandlerOutput::text(
            serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string()),
        ))
    }
}

// ============================================================================
// write_file
// ============================================================================

pub struct WriteFileTool {
    pub checkpoints: Option<CheckpointService>,
}

#[derive(Deserialize)]
struct WriteFileArgs {
    path: String,
    content: String,
}

#[async_trait]
impl ToolHandler for WriteFileTool {
    fn name(&self) -> &str {
        "write_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: WriteFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, true)?;
        if safe_path == canonical_root {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                "cannot overwrite workspace root directory itself",
            ));
        }
        if safe_path.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!(
                    "'{}' is a directory; cannot overwrite with write_file",
                    parsed.path
                ),
            ));
        }

        let norm_rel = to_workspace_rel(&canonical_root, &safe_path);
        let prepared_ckpt = match (&self.checkpoints, ctx.workspace_id.as_deref()) {
            (Some(ckpt), Some(ws_id)) => Some(
                ckpt.prepare_checkpoint(
                    ws_id,
                    &canonical_root,
                    Some(&ctx.task_id),
                    "write_file",
                    std::slice::from_ref(&norm_rel),
                    Some(&format!("Write {norm_rel}")),
                    &ctx.correlation_id,
                )
                .await?,
            ),
            _ => None,
        };

        if let Err(err) = atomic_write_bytes(&safe_path, parsed.content.as_bytes()).await {
            if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
                ckpt.abort_prepared_checkpoint(prep).await;
            }
            return Err(err);
        }

        let mut checkpoint_id = None;
        if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
            let cid = prep.checkpoint_id.clone();
            ckpt.finalize_checkpoint(prep, &canonical_root).await?;
            checkpoint_id = Some(cid);
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": "written",
                "path": parsed.path,
                "bytes": parsed.content.len(),
                "checkpoint_id": checkpoint_id,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// edit_file
// ============================================================================

pub struct EditFileTool {
    pub checkpoints: Option<CheckpointService>,
}

#[derive(Deserialize)]
struct EditFileArgs {
    path: String,
    target: String,
    replacement: String,
    #[serde(default)]
    replace_all: bool,
}

#[async_trait]
impl ToolHandler for EditFileTool {
    fn name(&self) -> &str {
        "edit_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: EditFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        if parsed.target.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_TOOL_ARGS",
                "target snippet cannot be empty",
            ));
        }

        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, false)?;
        let bytes = tokio::fs::read(&safe_path).await.map_err(|e| {
            CraftoriaError::validation(
                "FILE_NOT_FOUND",
                format!("cannot read '{}': {e}", parsed.path),
            )
        })?;
        let original = String::from_utf8(bytes).map_err(|_| {
            CraftoriaError::validation(
                "NON_UTF8_FILE",
                format!("'{}' is not valid UTF-8 text", parsed.path),
            )
        })?;

        let occurrences = original.match_indices(&parsed.target).count();
        if occurrences == 0 {
            return Err(CraftoriaError::validation(
                "TARGET_NOT_FOUND",
                format!("target snippet was not found in '{}'", parsed.path),
            ));
        }
        if occurrences > 1 && !parsed.replace_all {
            return Err(CraftoriaError::validation(
                "AMBIGUOUS_TARGET",
                format!(
                    "target snippet matched {occurrences} times in '{}'; include more context or set replace_all=true",
                    parsed.path
                ),
            ));
        }

        let (updated, replacements) = if parsed.replace_all {
            (
                original.replace(&parsed.target, &parsed.replacement),
                occurrences,
            )
        } else {
            (original.replacen(&parsed.target, &parsed.replacement, 1), 1)
        };

        let norm_rel = to_workspace_rel(&canonical_root, &safe_path);
        let prepared_ckpt = match (&self.checkpoints, ctx.workspace_id.as_deref()) {
            (Some(ckpt), Some(ws_id)) => Some(
                ckpt.prepare_checkpoint(
                    ws_id,
                    &canonical_root,
                    Some(&ctx.task_id),
                    "edit_file",
                    std::slice::from_ref(&norm_rel),
                    Some(&format!("Edit {norm_rel}")),
                    &ctx.correlation_id,
                )
                .await?,
            ),
            _ => None,
        };

        if let Err(err) = atomic_write_bytes(&safe_path, updated.as_bytes()).await {
            if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
                ckpt.abort_prepared_checkpoint(prep).await;
            }
            return Err(err);
        }

        let mut checkpoint_id = None;
        if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
            let cid = prep.checkpoint_id.clone();
            ckpt.finalize_checkpoint(prep, &canonical_root).await?;
            checkpoint_id = Some(cid);
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": "edited",
                "path": parsed.path,
                "replacements": replacements,
                "bytes": updated.len(),
                "checkpoint_id": checkpoint_id,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// search_files
// ============================================================================

pub struct SearchFilesTool;

#[derive(Deserialize)]
struct SearchFilesArgs {
    query: String,
    path: Option<String>,
    #[serde(default)]
    regex: bool,
    #[serde(default = "default_case_sensitive")]
    case_sensitive: bool,
    #[serde(default = "default_max_search_results")]
    max_results: usize,
}

fn default_case_sensitive() -> bool {
    true
}

fn default_max_search_results() -> usize {
    100
}

#[async_trait]
impl ToolHandler for SearchFilesTool {
    fn name(&self) -> &str {
        "search_files"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: SearchFilesArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        if parsed.query.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_TOOL_ARGS",
                "search query cannot be empty",
            ));
        }

        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let search_base =
            canonicalize_in_workspace(root, parsed.path.as_deref().unwrap_or(""), false)?;

        let compiled_regex = if parsed.regex {
            Some(
                RegexBuilder::new(&parsed.query)
                    .case_insensitive(!parsed.case_sensitive)
                    .size_limit(1 << 20)
                    .build()
                    .map_err(|e| {
                        CraftoriaError::validation("INVALID_REGEX", format!("invalid regex: {e}"))
                    })?,
            )
        } else {
            None
        };
        let query_lower = if !parsed.regex && !parsed.case_sensitive {
            Some(parsed.query.to_lowercase())
        } else {
            None
        };

        let max_results = parsed.max_results.clamp(1, 500);
        let mut queue = VecDeque::from([search_base]);
        let mut matches = Vec::new();
        let mut truncated = false;

        while let Some(target_path) = queue.pop_front() {
            if matches.len() >= max_results {
                truncated = true;
                break;
            }

            let sym_meta = match tokio::fs::symlink_metadata(&target_path).await {
                Ok(m) => m,
                Err(_) => continue,
            };
            if sym_meta.file_type().is_symlink() {
                // Never follow symlinks escaping the workspace root.
                match tokio::fs::canonicalize(&target_path).await {
                    Ok(real) if real.starts_with(&canonical_root) => {}
                    _ => continue,
                }
            }

            let meta = match tokio::fs::metadata(&target_path).await {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.is_dir() {
                if sym_meta.file_type().is_symlink() {
                    continue;
                }
                let mut rd = match tokio::fs::read_dir(&target_path).await {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let mut children = Vec::new();
                while let Ok(Some(entry)) = rd.next_entry().await {
                    children.push(entry.path());
                }
                children.sort();
                for child in children {
                    let fname = child.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if is_skipped_search_dir(fname)
                        || is_protected_db_file(fname)
                        || fname.starts_with(".craftoria_tmp_")
                        || crate::security::path_guard::is_protected_path(&child, &canonical_root)
                    {
                        continue;
                    }
                    queue.push_back(child);
                }
                continue;
            }

            if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
                continue;
            }
            let bytes = match tokio::fs::read(&target_path).await {
                Ok(b) => b,
                Err(_) => continue,
            };
            if bytes.contains(&0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };

            let rel = to_workspace_rel(&canonical_root, &target_path);
            for (idx, line) in text.lines().enumerate() {
                let matched = if let Some(re) = compiled_regex.as_ref() {
                    re.is_match(line)
                } else if let Some(q_low) = query_lower.as_ref() {
                    line.to_lowercase().contains(q_low)
                } else {
                    line.contains(&parsed.query)
                };
                if matched {
                    matches.push(serde_json::json!({
                        "path": rel,
                        "line": idx + 1,
                        "text": cap_utf8_bytes(line, 512),
                    }));
                    if matches.len() >= max_results {
                        truncated = true;
                        break;
                    }
                }
            }
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "query": parsed.query,
                "match_count": matches.len(),
                "truncated": truncated,
                "matches": matches,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// move_file
// ============================================================================

pub struct MoveFileTool {
    pub checkpoints: Option<CheckpointService>,
}

#[derive(Deserialize)]
struct MoveFileArgs {
    source_path: String,
    destination_path: String,
    #[serde(default)]
    overwrite: bool,
}

#[async_trait]
impl ToolHandler for MoveFileTool {
    fn name(&self) -> &str {
        "move_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: MoveFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let src = canonicalize_in_workspace(root, &parsed.source_path, false)?;
        let dst = canonicalize_in_workspace(root, &parsed.destination_path, true)?;

        if src == canonical_root || dst == canonical_root {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                "cannot move or overwrite the workspace root directory",
            ));
        }

        if src == dst {
            return Ok(ToolHandlerOutput::text(
                serde_json::json!({
                    "status": "moved",
                    "source_path": parsed.source_path,
                    "destination_path": parsed.destination_path,
                })
                .to_string(),
            ));
        }

        if let Ok(dst_meta) = tokio::fs::symlink_metadata(&dst).await {
            if !parsed.overwrite {
                return Err(CraftoriaError::validation(
                    "DESTINATION_EXISTS",
                    format!(
                        "destination '{}' already exists and overwrite=false",
                        parsed.destination_path
                    ),
                ));
            }
            if dst_meta.is_dir() {
                return Err(CraftoriaError::validation(
                    "DESTINATION_IS_DIRECTORY",
                    format!("cannot overwrite directory '{}'", parsed.destination_path),
                ));
            }
        }

        let src_rel = to_workspace_rel(&canonical_root, &src);
        let dst_rel = to_workspace_rel(&canonical_root, &dst);
        let prepared_ckpt = match (&self.checkpoints, ctx.workspace_id.as_deref()) {
            (Some(ckpt), Some(ws_id)) => Some(
                ckpt.prepare_checkpoint(
                    ws_id,
                    &canonical_root,
                    Some(&ctx.task_id),
                    "move_file",
                    &[src_rel.clone(), dst_rel.clone()],
                    Some(&format!("Move {src_rel} -> {dst_rel}")),
                    &ctx.correlation_id,
                )
                .await?,
            ),
            _ => None,
        };

        if let Some(parent) = dst.parent()
            && let Err(e) = tokio::fs::create_dir_all(parent).await
        {
            if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
                ckpt.abort_prepared_checkpoint(prep).await;
            }
            return Err(CraftoriaError::Internal(format!(
                "failed to create destination directories: {e}"
            )));
        }

        if let Err(e) = tokio::fs::rename(&src, &dst).await {
            if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
                ckpt.abort_prepared_checkpoint(prep).await;
            }
            return Err(CraftoriaError::Internal(format!(
                "failed to move '{}' to '{}': {e}",
                parsed.source_path, parsed.destination_path
            )));
        }

        let mut checkpoint_id = None;
        if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
            let cid = prep.checkpoint_id.clone();
            ckpt.finalize_checkpoint(prep, &canonical_root).await?;
            checkpoint_id = Some(cid);
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": "moved",
                "source_path": parsed.source_path,
                "destination_path": parsed.destination_path,
                "checkpoint_id": checkpoint_id,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// delete_file
// ============================================================================

pub struct DeleteFileTool {
    pub checkpoints: Option<CheckpointService>,
}

#[derive(Deserialize)]
struct DeleteFileArgs {
    path: String,
}

#[async_trait]
impl ToolHandler for DeleteFileTool {
    fn name(&self) -> &str {
        "delete_file"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: DeleteFileArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let root = require_workspace_root(ctx)?;
        let canonical_root = canonicalize_in_workspace(root, "", false)?;
        let safe_path = canonicalize_in_workspace(root, &parsed.path, false)?;
        if safe_path == canonical_root {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                "cannot delete workspace root directory",
            ));
        }

        let meta = tokio::fs::symlink_metadata(&safe_path).await.map_err(|e| {
            CraftoriaError::validation(
                "FILE_NOT_FOUND",
                format!("cannot delete '{}': {e}", parsed.path),
            )
        })?;
        if meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!(
                    "'{}' is a directory; delete_file only removes files",
                    parsed.path
                ),
            ));
        }

        let norm_rel = to_workspace_rel(&canonical_root, &safe_path);
        let prepared_ckpt = match (&self.checkpoints, ctx.workspace_id.as_deref()) {
            (Some(ckpt), Some(ws_id)) => Some(
                ckpt.prepare_checkpoint(
                    ws_id,
                    &canonical_root,
                    Some(&ctx.task_id),
                    "delete_file",
                    std::slice::from_ref(&norm_rel),
                    Some(&format!("Delete {norm_rel}")),
                    &ctx.correlation_id,
                )
                .await?,
            ),
            _ => None,
        };

        if let Err(e) = tokio::fs::remove_file(&safe_path).await {
            if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
                ckpt.abort_prepared_checkpoint(prep).await;
            }
            return Err(CraftoriaError::Internal(format!(
                "failed to delete file '{}': {e}",
                parsed.path
            )));
        }

        let mut checkpoint_id = None;
        if let (Some(ckpt), Some(prep)) = (&self.checkpoints, prepared_ckpt) {
            let cid = prep.checkpoint_id.clone();
            ckpt.finalize_checkpoint(prep, &canonical_root).await?;
            checkpoint_id = Some(cid);
        }

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": "deleted",
                "path": parsed.path,
                "checkpoint_id": checkpoint_id,
            })
            .to_string(),
        ))
    }
}
