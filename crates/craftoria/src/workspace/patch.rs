use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::core::error::{CraftoriaError, Result};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::Database;
use crate::workspace::checkpoint::CheckpointService;
use crate::workspace::models::{
    PatchApplyOutcome, PatchFileSummary, PatchOperation, PatchPreview, StructuredFilePatch,
    StructuredPatchHunk, atomic_write_bytes, resolve_canonical_workspace_root,
};

#[derive(Debug, Clone)]
pub enum PatchInput {
    Unified {
        patch: String,
        fallback_path: Option<String>,
    },
    Structured {
        files: Vec<StructuredFilePatch>,
    },
}

#[derive(Debug, Clone)]
struct ParsedHunk {
    old_start: Option<usize>,
    old_count: Option<usize>,
    new_count: Option<usize>,
    lines: Vec<String>,
}

#[derive(Debug, Clone)]
struct NormalizedFilePatch {
    path: String,
    operation: PatchOperation,
    hunks: Vec<ParsedHunk>,
}

struct StagedFileChange {
    rel_path: String,
    safe_path: PathBuf,
    operation: PatchOperation,
    hunks_count: usize,
    lines_added: usize,
    lines_removed: usize,
    prior_bytes: Option<Vec<u8>>,
    next_bytes: Option<Vec<u8>>,
}

/// Manages `G3` structured & unified patch parsing, hunk validation, preview, and atomic multi-file application.
#[derive(Clone)]
pub struct PatchService {
    db: Database,
    checkpoints: CheckpointService,
}

impl PatchService {
    pub fn new(db: Database, checkpoints: CheckpointService) -> Self {
        Self { db, checkpoints }
    }

    /// Extract all normalized target relative paths from a `PatchInput` (used by `E3` `file_scope`
    /// enforcement before tool dispatch so multi-file patches cannot smuggle out-of-scope paths).
    pub fn extract_target_paths(input: &PatchInput) -> Result<Vec<String>> {
        let normalized = normalize_patch_input(input)?;
        Ok(normalized.into_iter().map(|f| f.path).collect())
    }

    /// Validate and preview a patch against current files on disk without mutating workspace files (`G3`).
    pub async fn preview_patch(
        &self,
        workspace_id: &str,
        input: PatchInput,
    ) -> Result<PatchPreview> {
        let canonical_root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;

        let parsed = normalize_patch_input(&input)?;
        let mut summaries = Vec::with_capacity(parsed.len());
        let mut all_valid = true;
        let mut total_added = 0usize;
        let mut total_removed = 0usize;

        for file_patch in parsed {
            match stage_single_file(&canonical_root, &file_patch).await {
                Ok(staged) => {
                    total_added += staged.lines_added;
                    total_removed += staged.lines_removed;
                    summaries.push(PatchFileSummary {
                        path: staged.rel_path,
                        operation: staged.operation,
                        hunks_count: staged.hunks_count,
                        lines_added: staged.lines_added,
                        lines_removed: staged.lines_removed,
                        valid: true,
                        error: None,
                    });
                }
                Err(err) => {
                    // Propagate `I6` workspace boundary violations immediately (`403`).
                    if matches!(err, CraftoriaError::Forbidden { .. }) {
                        return Err(err);
                    }
                    all_valid = false;
                    let (added, removed) = count_hunk_delta(&file_patch.hunks);
                    summaries.push(PatchFileSummary {
                        path: file_patch.path,
                        operation: file_patch.operation,
                        hunks_count: file_patch.hunks.len(),
                        lines_added: added,
                        lines_removed: removed,
                        valid: false,
                        error: Some(err.client_message()),
                    });
                }
            }
        }

        Ok(PatchPreview {
            valid: all_valid,
            total_files: summaries.len(),
            total_added,
            total_removed,
            files: summaries,
        })
    }

    /// Validate all target paths & hunks in memory, capture a single `G7` checkpoint, and apply atomically (`G3`).
    pub async fn apply_patch(
        &self,
        workspace_id: &str,
        task_id: Option<&str>,
        input: PatchInput,
        correlation_id: &str,
    ) -> Result<PatchApplyOutcome> {
        let canonical_root = resolve_canonical_workspace_root(&self.db, workspace_id).await?;

        let parsed = normalize_patch_input(&input)?;

        // Stage & validate EVERY file and EVERY hunk in memory before creating a checkpoint or touching disk (`AC-G3-001`).
        let mut staged_changes = Vec::with_capacity(parsed.len());
        let mut target_paths = Vec::with_capacity(parsed.len());
        for file_patch in &parsed {
            let staged = stage_single_file(&canonical_root, file_patch).await?;
            target_paths.push(staged.rel_path.clone());
            staged_changes.push(staged);
        }

        // Capture `G7` pre-edit checkpoint across all affected paths; abort if checkpoint creation fails.
        let prepared_ckpt = self
            .checkpoints
            .prepare_checkpoint(
                workspace_id,
                &canonical_root,
                task_id,
                "patch_file",
                &target_paths,
                Some(&format!("Patch {} file(s)", staged_changes.len())),
                correlation_id,
            )
            .await?;

        let mut applied_count = 0usize;
        let apply_res: Result<()> = async {
            for change in &staged_changes {
                match &change.next_bytes {
                    Some(bytes) => {
                        atomic_write_bytes(&change.safe_path, bytes).await?;
                    }
                    None => {
                        tokio::fs::remove_file(&change.safe_path)
                            .await
                            .map_err(|e| {
                                CraftoriaError::Internal(format!(
                                    "failed to delete '{}' during patch apply: {e}",
                                    change.rel_path
                                ))
                            })?;
                    }
                }
                applied_count += 1;
            }
            Ok(())
        }
        .await;

        if let Err(err) = apply_res {
            for change in staged_changes.iter().take(applied_count).rev() {
                match &change.prior_bytes {
                    Some(bytes) => {
                        let _ = atomic_write_bytes(&change.safe_path, bytes).await;
                    }
                    None => {
                        let _ = tokio::fs::remove_file(&change.safe_path).await;
                    }
                }
            }
            self.checkpoints
                .abort_prepared_checkpoint(prepared_ckpt)
                .await;
            return Err(err);
        }

        let ckpt_id = prepared_ckpt.checkpoint_id.clone();
        self.checkpoints
            .finalize_checkpoint(prepared_ckpt, &canonical_root)
            .await?;

        let mut total_added = 0usize;
        let mut total_removed = 0usize;
        let summaries: Vec<PatchFileSummary> = staged_changes
            .into_iter()
            .map(|c| {
                total_added += c.lines_added;
                total_removed += c.lines_removed;
                PatchFileSummary {
                    path: c.rel_path,
                    operation: c.operation,
                    hunks_count: c.hunks_count,
                    lines_added: c.lines_added,
                    lines_removed: c.lines_removed,
                    valid: true,
                    error: None,
                }
            })
            .collect();

        Ok(PatchApplyOutcome {
            checkpoint_id: ckpt_id,
            applied_files: summaries,
            total_added,
            total_removed,
        })
    }
}

fn normalize_patch_input(input: &PatchInput) -> Result<Vec<NormalizedFilePatch>> {
    let parsed = match input {
        PatchInput::Unified {
            patch,
            fallback_path,
        } => parse_unified_diff(patch, fallback_path.as_deref())?,
        PatchInput::Structured { files } => normalize_structured_files(files)?,
    };

    if parsed.is_empty() {
        return Err(CraftoriaError::validation(
            "EMPTY_PATCH",
            "patch contains no file operations",
        ));
    }

    let mut seen = HashSet::new();
    for f in &parsed {
        if f.hunks.is_empty() {
            return Err(CraftoriaError::validation(
                "EMPTY_PATCH_HUNKS",
                format!("patch for '{}' contains no hunks", f.path),
            ));
        }
        if !seen.insert(f.path.clone()) {
            return Err(CraftoriaError::validation(
                "DUPLICATE_PATCH_TARGET",
                format!(
                    "patch modifies '{}' multiple times in one patch set",
                    f.path
                ),
            ));
        }
    }

    Ok(parsed)
}

fn normalize_structured_files(files: &[StructuredFilePatch]) -> Result<Vec<NormalizedFilePatch>> {
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let trimmed = f.path.trim();
        if trimmed.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_PATCH",
                "structured file patch has empty path",
            ));
        }
        let op = f.operation.unwrap_or(PatchOperation::Modify);
        let hunks = f
            .hunks
            .iter()
            .map(parse_structured_hunk)
            .collect::<Result<Vec<_>>>()?;
        out.push(NormalizedFilePatch {
            path: trimmed.to_string(),
            operation: op,
            hunks,
        });
    }
    Ok(out)
}

fn parse_structured_hunk(h: &StructuredPatchHunk) -> Result<ParsedHunk> {
    if h.lines.is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_PATCH_HUNK",
            "patch hunk lines cannot be empty",
        ));
    }
    for line in &h.lines {
        if !(line.starts_with(' ')
            || line.starts_with('+')
            || line.starts_with('-')
            || line.is_empty())
        {
            return Err(CraftoriaError::validation(
                "INVALID_PATCH_HUNK",
                format!("invalid patch hunk line prefix: '{line}'"),
            ));
        }
    }
    Ok(ParsedHunk {
        old_start: h.old_start,
        old_count: h.old_count,
        new_count: h.new_count,
        lines: h.lines.clone(),
    })
}

fn parse_unified_diff(
    patch: &str,
    fallback_path: Option<&str>,
) -> Result<Vec<NormalizedFilePatch>> {
    let normalized_text = patch.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized_text.lines().collect();
    if lines.is_empty() {
        return Err(CraftoriaError::validation(
            "EMPTY_PATCH",
            "unified patch payload is empty",
        ));
    }

    let mut files: Vec<NormalizedFilePatch> = Vec::new();
    let mut idx = 0usize;
    let mut cur_old: Option<String> = None;
    let mut cur_new: Option<String> = None;
    let mut cur_hunks: Vec<ParsedHunk> = Vec::new();

    let flush_current = |files: &mut Vec<NormalizedFilePatch>,
                         cur_old: &mut Option<String>,
                         cur_new: &mut Option<String>,
                         cur_hunks: &mut Vec<ParsedHunk>|
     -> Result<()> {
        if cur_old.is_none() && cur_new.is_none() && cur_hunks.is_empty() {
            return Ok(());
        }
        let old_p = cur_old.take();
        let new_p = cur_new.take();
        let hunks = std::mem::take(cur_hunks);

        let (path, op) = match (old_p.as_deref(), new_p.as_deref()) {
            (Some("/dev/null"), Some(n)) => (strip_diff_prefix(n, "b/"), PatchOperation::Create),
            (Some(o), Some("/dev/null")) => (strip_diff_prefix(o, "a/"), PatchOperation::Delete),
            (Some(o), Some(n)) => {
                let o_clean = strip_diff_prefix(o, "a/");
                let n_clean = strip_diff_prefix(n, "b/");
                if o_clean != n_clean {
                    return Err(CraftoriaError::validation(
                        "INVALID_PATCH",
                        format!(
                            "unified diff old/new file headers do not match ('{o_clean}' vs '{n_clean}')"
                        ),
                    ));
                }
                (n_clean, PatchOperation::Modify)
            }
            (None, None) => {
                if let Some(fb) = fallback_path {
                    (fb.trim().to_string(), PatchOperation::Modify)
                } else {
                    return Err(CraftoriaError::validation(
                        "INVALID_PATCH",
                        "unified patch is missing --- / +++ file headers",
                    ));
                }
            }
            _ => {
                return Err(CraftoriaError::validation(
                    "INVALID_PATCH",
                    "incomplete unified diff file header",
                ));
            }
        };

        if path.is_empty() || path == "/dev/null" {
            return Err(CraftoriaError::validation(
                "INVALID_PATCH",
                "unified diff resolved to invalid target path",
            ));
        }

        files.push(NormalizedFilePatch {
            path,
            operation: op,
            hunks,
        });
        Ok(())
    };

    while idx < lines.len() {
        let line = lines[idx];
        if line.starts_with("diff --git ") {
            flush_current(&mut files, &mut cur_old, &mut cur_new, &mut cur_hunks)?;
            idx += 1;
            continue;
        }
        if line.starts_with("index ")
            || line.starts_with("new file mode ")
            || line.starts_with("deleted file mode ")
            || line.starts_with("old mode ")
            || line.starts_with("new mode ")
        {
            idx += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            if !cur_hunks.is_empty() || cur_old.is_some() {
                flush_current(&mut files, &mut cur_old, &mut cur_new, &mut cur_hunks)?;
            }
            cur_old = Some(parse_header_path(rest));
            idx += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            cur_new = Some(parse_header_path(rest));
            idx += 1;
            continue;
        }
        if line.starts_with("@@ ") {
            let (old_start, old_count, _new_start, new_count) = parse_hunk_header(line)?;
            idx += 1;
            let mut hunk_lines = Vec::new();
            while idx < lines.len() {
                let hline = lines[idx];
                if hline.starts_with("@@ ")
                    || hline.starts_with("diff --git ")
                    || hline.starts_with("--- ")
                {
                    break;
                }
                if hline.starts_with(r"\ No newline at end of file") {
                    idx += 1;
                    continue;
                }
                if hline.starts_with(' ')
                    || hline.starts_with('+')
                    || hline.starts_with('-')
                    || hline.is_empty()
                {
                    hunk_lines.push(hline.to_string());
                    idx += 1;
                } else {
                    return Err(CraftoriaError::validation(
                        "INVALID_PATCH_HUNK",
                        format!("unexpected line inside patch hunk: '{hline}'"),
                    ));
                }
            }
            if hunk_lines.is_empty() {
                return Err(CraftoriaError::validation(
                    "INVALID_PATCH_HUNK",
                    "empty hunk body in unified patch",
                ));
            }
            cur_hunks.push(ParsedHunk {
                old_start: Some(old_start),
                old_count: Some(old_count),
                new_count: Some(new_count),
                lines: hunk_lines,
            });
            continue;
        }
        idx += 1;
    }

    flush_current(&mut files, &mut cur_old, &mut cur_new, &mut cur_hunks)?;
    Ok(files)
}

fn parse_header_path(raw: &str) -> String {
    let before_tab = raw.split('\t').next().unwrap_or(raw).trim();
    before_tab
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(before_tab)
        .to_string()
}

fn strip_diff_prefix(path: &str, prefix: &str) -> String {
    if path == "/dev/null" {
        return path.to_string();
    }
    path.strip_prefix(prefix).unwrap_or(path).to_string()
}

fn parse_hunk_header(header: &str) -> Result<(usize, usize, usize, usize)> {
    let rest = header
        .strip_prefix("@@ ")
        .and_then(|s| s.split(" @@").next())
        .ok_or_else(|| {
            CraftoriaError::validation(
                "INVALID_PATCH_HUNK",
                format!("malformed hunk header: '{header}'"),
            )
        })?;
    let mut parts = rest.split_whitespace();
    let old_part = parts.next().ok_or_else(|| {
        CraftoriaError::validation("INVALID_PATCH_HUNK", "missing old range in hunk header")
    })?;
    let new_part = parts.next().ok_or_else(|| {
        CraftoriaError::validation("INVALID_PATCH_HUNK", "missing new range in hunk header")
    })?;

    let (os, oc) = parse_range_spec(old_part.strip_prefix('-').ok_or_else(|| {
        CraftoriaError::validation("INVALID_PATCH_HUNK", "old range must start with '-'")
    })?)?;
    let (ns, nc) = parse_range_spec(new_part.strip_prefix('+').ok_or_else(|| {
        CraftoriaError::validation("INVALID_PATCH_HUNK", "new range must start with '+'")
    })?)?;

    Ok((os, oc, ns, nc))
}

fn parse_range_spec(spec: &str) -> Result<(usize, usize)> {
    if let Some((start_s, count_s)) = spec.split_once(',') {
        let start = start_s.parse::<usize>().map_err(|_| {
            CraftoriaError::validation(
                "INVALID_PATCH_HUNK",
                format!("invalid hunk start '{start_s}'"),
            )
        })?;
        let count = count_s.parse::<usize>().map_err(|_| {
            CraftoriaError::validation(
                "INVALID_PATCH_HUNK",
                format!("invalid hunk count '{count_s}'"),
            )
        })?;
        Ok((start, count))
    } else {
        let start = spec.parse::<usize>().map_err(|_| {
            CraftoriaError::validation("INVALID_PATCH_HUNK", format!("invalid hunk line '{spec}'"))
        })?;
        Ok((start, 1))
    }
}

async fn stage_single_file(
    canonical_root: &Path,
    patch: &NormalizedFilePatch,
) -> Result<StagedFileChange> {
    let allow_nonexistent = patch.operation == PatchOperation::Create;
    let safe_path = canonicalize_in_workspace(canonical_root, &patch.path, allow_nonexistent)?;
    if safe_path == canonical_root {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            "cannot patch workspace root directory",
        ));
    }

    let rel_norm = safe_path
        .strip_prefix(canonical_root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .map_err(|_| {
            CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                format!("patch target '{}' escaped workspace root", patch.path),
            )
        })?;

    let prior_bytes: Option<Vec<u8>> = match tokio::fs::read(&safe_path).await {
        Ok(b) => {
            if patch.operation == PatchOperation::Create {
                return Err(CraftoriaError::validation(
                    "FILE_ALREADY_EXISTS",
                    format!("cannot create '{}' because it already exists", patch.path),
                ));
            }
            Some(b)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if patch.operation == PatchOperation::Create {
                None
            } else {
                return Err(CraftoriaError::not_found(
                    "FILE_NOT_FOUND",
                    format!("patch target '{}' does not exist", patch.path),
                ));
            }
        }
        Err(e) => {
            return Err(CraftoriaError::Internal(format!(
                "failed reading '{}': {e}",
                patch.path
            )));
        }
    };

    let (uses_crlf, had_trailing_newline, mut file_lines): (bool, bool, Vec<String>) =
        if let Some(bytes) = &prior_bytes {
            if bytes.contains(&0) {
                return Err(CraftoriaError::validation(
                    "NON_UTF8_FILE",
                    format!("'{}' is binary and cannot be text-patched", patch.path),
                ));
            }
            let text = std::str::from_utf8(bytes).map_err(|_| {
                CraftoriaError::validation(
                    "NON_UTF8_FILE",
                    format!("'{}' is not valid UTF-8 text", patch.path),
                )
            })?;
            let uses_crlf = text.contains("\r\n");
            let normalized = if uses_crlf {
                text.replace("\r\n", "\n")
            } else {
                text.to_string()
            };
            let had_nl = normalized.ends_with('\n');
            let lines = split_lines_exact(&normalized);
            (uses_crlf, had_nl, lines)
        } else {
            (false, true, Vec::new())
        };

    let mut line_offset: isize = 0;
    let mut total_added = 0usize;
    let mut total_removed = 0usize;

    for (h_idx, hunk) in patch.hunks.iter().enumerate() {
        let mut expected_old: Vec<String> = Vec::new();
        let mut replacement_new: Vec<String> = Vec::new();

        for raw_line in &hunk.lines {
            if let Some(rest) = raw_line.strip_prefix(' ') {
                expected_old.push(rest.to_string());
                replacement_new.push(rest.to_string());
            } else if raw_line.is_empty() {
                expected_old.push(String::new());
                replacement_new.push(String::new());
            } else if let Some(rest) = raw_line.strip_prefix('-') {
                expected_old.push(rest.to_string());
                total_removed += 1;
            } else if let Some(rest) = raw_line.strip_prefix('+') {
                replacement_new.push(rest.to_string());
                total_added += 1;
            }
        }

        if let Some(exp_oc) = hunk.old_count
            && exp_oc != expected_old.len()
        {
            return Err(CraftoriaError::validation(
                "HUNK_COUNT_MISMATCH",
                format!(
                    "hunk #{} in '{}' expected {} old lines, found {}",
                    h_idx + 1,
                    rel_norm,
                    exp_oc,
                    expected_old.len()
                ),
            ));
        }
        if let Some(exp_nc) = hunk.new_count
            && exp_nc != replacement_new.len()
        {
            return Err(CraftoriaError::validation(
                "HUNK_COUNT_MISMATCH",
                format!(
                    "hunk #{} in '{}' expected {} new lines, found {}",
                    h_idx + 1,
                    rel_norm,
                    exp_nc,
                    replacement_new.len()
                ),
            ));
        }

        let insert_idx = if let Some(old_start) = hunk.old_start {
            let base = if old_start == 0 {
                0isize
            } else {
                (old_start as isize) - 1 + line_offset
            };
            if base < 0 || (base as usize) + expected_old.len() > file_lines.len() {
                return Err(CraftoriaError::validation(
                    "HUNK_MISMATCH",
                    format!(
                        "hunk #{} in '{}' out of range at line {} (file has {} lines)",
                        h_idx + 1,
                        rel_norm,
                        old_start,
                        file_lines.len()
                    ),
                ));
            }
            let pos = base as usize;
            if file_lines[pos..pos + expected_old.len()] != expected_old[..] {
                return Err(CraftoriaError::validation(
                    "HUNK_MISMATCH",
                    format!(
                        "hunk #{} context mismatch in '{}' at line {}",
                        h_idx + 1,
                        rel_norm,
                        old_start
                    ),
                ));
            }
            pos
        } else {
            find_unique_line_block(&file_lines, &expected_old, &rel_norm, h_idx + 1)?
        };

        let delta = (replacement_new.len() as isize) - (expected_old.len() as isize);
        file_lines.splice(insert_idx..insert_idx + expected_old.len(), replacement_new);
        line_offset += delta;
    }

    let next_bytes = if patch.operation == PatchOperation::Delete {
        if !file_lines.is_empty() {
            return Err(CraftoriaError::validation(
                "HUNK_MISMATCH",
                format!(
                    "delete patch for '{}' did not consume all file lines ({} remaining)",
                    rel_norm,
                    file_lines.len()
                ),
            ));
        }
        None
    } else {
        let mut joined = file_lines.join("\n");
        if !file_lines.is_empty()
            && (had_trailing_newline || patch.operation == PatchOperation::Create)
        {
            joined.push('\n');
        }
        if uses_crlf {
            joined = joined.replace('\n', "\r\n");
        }
        Some(joined.into_bytes())
    };

    Ok(StagedFileChange {
        rel_path: rel_norm,
        safe_path,
        operation: patch.operation,
        hunks_count: patch.hunks.len(),
        lines_added: total_added,
        lines_removed: total_removed,
        prior_bytes,
        next_bytes,
    })
}

fn split_lines_exact(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let stripped = text.strip_suffix('\n').unwrap_or(text);
    stripped.split('\n').map(str::to_string).collect()
}

fn find_unique_line_block(
    file_lines: &[String],
    needle: &[String],
    rel_path: &str,
    hunk_num: usize,
) -> Result<usize> {
    if needle.is_empty() {
        return Ok(0);
    }
    if needle.len() > file_lines.len() {
        return Err(CraftoriaError::validation(
            "HUNK_MISMATCH",
            format!("hunk #{hunk_num} in '{rel_path}' exceeds file line count"),
        ));
    }
    let mut matches = Vec::new();
    for i in 0..=(file_lines.len() - needle.len()) {
        if file_lines[i..i + needle.len()] == needle[..] {
            matches.push(i);
        }
    }
    match matches.len() {
        0 => Err(CraftoriaError::validation(
            "HUNK_MISMATCH",
            format!("hunk #{hunk_num} context not found in '{rel_path}'"),
        )),
        1 => Ok(matches[0]),
        n => Err(CraftoriaError::validation(
            "AMBIGUOUS_HUNK",
            format!("hunk #{hunk_num} matched {n} locations in '{rel_path}'; specify old_start"),
        )),
    }
}

fn count_hunk_delta(hunks: &[ParsedHunk]) -> (usize, usize) {
    let mut added = 0usize;
    let mut removed = 0usize;
    for h in hunks {
        for l in &h.lines {
            if l.starts_with('+') {
                added += 1;
            } else if l.starts_with('-') {
                removed += 1;
            }
        }
    }
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn patch_unit_crlf_preservation_structured_delete_and_error_guards() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(tmp.path()).expect("canon root");

        // 1. CRLF line endings preserved across `stage_single_file`.
        let crlf_path = root.join("win.txt");
        std::fs::write(&crlf_path, b"first\r\nsecond\r\nthird\r\n").unwrap();
        let unified_crlf = "\
--- a/win.txt
+++ b/win.txt
@@ -1,3 +1,3 @@
 first
-second
+updated_second
 third
";
        let normalized = normalize_patch_input(&PatchInput::Unified {
            patch: unified_crlf.to_string(),
            fallback_path: None,
        })
        .unwrap();
        assert_eq!(normalized.len(), 1);
        let staged = stage_single_file(&root, &normalized[0]).await.unwrap();
        assert_eq!(
            staged.next_bytes.as_deref().unwrap(),
            b"first\r\nupdated_second\r\nthird\r\n"
        );

        // 2. Ambiguous hunk without `old_start` is rejected as `AMBIGUOUS_HUNK`.
        std::fs::write(&crlf_path, b"dup\nkeep\ndup\n").unwrap();
        let ambiguous = normalize_patch_input(&PatchInput::Structured {
            files: vec![StructuredFilePatch {
                path: "win.txt".into(),
                old_path: None,
                operation: Some(PatchOperation::Modify),
                hunks: vec![StructuredPatchHunk {
                    old_start: None,
                    old_count: None,
                    new_start: None,
                    new_count: None,
                    lines: vec!["-dup".into(), "+unique".into()],
                }],
            }],
        })
        .unwrap();
        let amb_err = match stage_single_file(&root, &ambiguous[0]).await {
            Ok(_) => panic!("expected ambiguous hunk error"),
            Err(e) => e,
        };
        assert!(matches!(
            amb_err,
            CraftoriaError::Validation {
                code: "AMBIGUOUS_HUNK",
                ..
            }
        ));

        // 3. Duplicate target paths in one patch set are rejected (`DUPLICATE_PATCH_TARGET`).
        let dup_err = normalize_patch_input(&PatchInput::Structured {
            files: vec![
                StructuredFilePatch {
                    path: "win.txt".into(),
                    old_path: None,
                    operation: Some(PatchOperation::Modify),
                    hunks: vec![StructuredPatchHunk {
                        old_start: Some(1),
                        old_count: None,
                        new_start: None,
                        new_count: None,
                        lines: vec!["-dup".into(), "+one".into()],
                    }],
                },
                StructuredFilePatch {
                    path: "win.txt".into(),
                    old_path: None,
                    operation: Some(PatchOperation::Modify),
                    hunks: vec![StructuredPatchHunk {
                        old_start: Some(3),
                        old_count: None,
                        new_start: None,
                        new_count: None,
                        lines: vec!["-dup".into(), "+two".into()],
                    }],
                },
            ],
        })
        .unwrap_err();
        assert!(matches!(
            dup_err,
            CraftoriaError::Validation {
                code: "DUPLICATE_PATCH_TARGET",
                ..
            }
        ));

        // 4. Delete patch consumes entire file -> `next_bytes == None`; partial delete is rejected.
        let del_target = root.join("gone.txt");
        std::fs::write(&del_target, "line1\nline2\n").unwrap();
        let partial_del = normalize_patch_input(&PatchInput::Structured {
            files: vec![StructuredFilePatch {
                path: "gone.txt".into(),
                old_path: None,
                operation: Some(PatchOperation::Delete),
                hunks: vec![StructuredPatchHunk {
                    old_start: Some(1),
                    old_count: Some(1),
                    new_start: None,
                    new_count: None,
                    lines: vec!["-line1".into()],
                }],
            }],
        })
        .unwrap();
        let part_err = match stage_single_file(&root, &partial_del[0]).await {
            Ok(_) => panic!("expected partial delete failure"),
            Err(e) => e,
        };
        assert!(matches!(
            part_err,
            CraftoriaError::Validation {
                code: "HUNK_MISMATCH",
                ..
            }
        ));

        let full_del_diff = "\
--- a/gone.txt
+++ /dev/null
@@ -1,2 +0,0 @@
-line1
-line2
";
        let full_del = normalize_patch_input(&PatchInput::Unified {
            patch: full_del_diff.to_string(),
            fallback_path: None,
        })
        .unwrap();
        assert_eq!(full_del[0].operation, PatchOperation::Delete);
        let del_staged = stage_single_file(&root, &full_del[0]).await.unwrap();
        assert!(del_staged.next_bytes.is_none());
    }
}
