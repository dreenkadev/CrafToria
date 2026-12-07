use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::core::error::{CraftoriaError, Result};
use crate::security::path_guard::canonicalize_in_workspace;
use crate::storage::Database;

/// Parsed `G6` file context reference (`path`, optional 1-based inclusive `start_line..=end_line`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReferenceSpec {
    pub path: String,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
}

/// Parse a `G6` file reference string such as `"src/main.rs"`, `"src/main.rs:1-50"`,
/// `"src/main.rs:12"`, or `"src/main.rs#L1-L50"`.
pub fn parse_file_reference_spec(raw: &str) -> Result<FileReferenceSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_FILE_REFERENCE",
            "file reference path cannot be empty",
        ));
    }

    if let Some((path_part, frag)) = trimmed.rsplit_once("#L")
        && !path_part.is_empty()
        && let Some((start, end)) = parse_line_range_suffix(frag, true)?
    {
        return Ok(FileReferenceSpec {
            path: path_part.to_string(),
            start_line: Some(start),
            end_line: end,
        });
    }

    if let Some((path_part, suffix)) = trimmed.rsplit_once(':')
        && !path_part.is_empty()
        && !suffix.is_empty()
        // Avoid mis-parsing Windows drive prefixes like `C:\foo` (which will be rejected by I6 anyway)
        && !(path_part.len() == 1 && path_part.chars().all(|c| c.is_ascii_alphabetic()))
        && suffix
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-')
        && let Some((start, end)) = parse_line_range_suffix(suffix, false)?
    {
        return Ok(FileReferenceSpec {
            path: path_part.to_string(),
            start_line: Some(start),
            end_line: end,
        });
    }

    Ok(FileReferenceSpec {
        path: trimmed.to_string(),
        start_line: None,
        end_line: None,
    })
}

fn parse_line_range_suffix(
    suffix: &str,
    allow_l_prefix: bool,
) -> Result<Option<(usize, Option<usize>)>> {
    if let Some((a, b)) = suffix.split_once('-') {
        let b_clean = if allow_l_prefix {
            b.strip_prefix('L').unwrap_or(b)
        } else {
            b
        };
        if a.is_empty()
            || b_clean.is_empty()
            || !a.bytes().all(|c| c.is_ascii_digit())
            || !b_clean.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(CraftoriaError::validation(
                "INVALID_LINE_RANGE",
                format!("invalid line range suffix '{suffix}'"),
            ));
        }
        let start: usize = a.parse().map_err(|_| {
            CraftoriaError::validation("INVALID_LINE_RANGE", "start_line out of range")
        })?;
        let end: usize = b_clean.parse().map_err(|_| {
            CraftoriaError::validation("INVALID_LINE_RANGE", "end_line out of range")
        })?;
        if start == 0 || end < start {
            return Err(CraftoriaError::validation(
                "INVALID_LINE_RANGE",
                "start_line must be >= 1 and end_line >= start_line",
            ));
        }
        return Ok(Some((start, Some(end))));
    }

    if !suffix.bytes().all(|c| c.is_ascii_digit()) {
        return Err(CraftoriaError::validation(
            "INVALID_LINE_RANGE",
            format!("invalid line number '{suffix}'"),
        ));
    }
    let line: usize = suffix
        .parse()
        .map_err(|_| CraftoriaError::validation("INVALID_LINE_RANGE", "line out of range"))?;
    if line == 0 {
        return Err(CraftoriaError::validation(
            "INVALID_LINE_RANGE",
            "line number must be >= 1",
        ));
    }
    Ok(Some((line, Some(line))))
}

/// Format a `FileReferenceSpec` into canonical string form (`"path"` or `"path:start-end"`).
pub fn format_file_reference_spec(
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_FILE_REFERENCE",
            "file reference path cannot be empty",
        ));
    }
    match (start_line, end_line) {
        (None, None) => Ok(trimmed.to_string()),
        (Some(s), None) => {
            if s == 0 {
                return Err(CraftoriaError::validation(
                    "INVALID_LINE_RANGE",
                    "start_line must be >= 1",
                ));
            }
            Ok(format!("{trimmed}:{s}-{s}"))
        }
        (None, Some(e)) => {
            if e == 0 {
                return Err(CraftoriaError::validation(
                    "INVALID_LINE_RANGE",
                    "end_line must be >= 1",
                ));
            }
            Ok(format!("{trimmed}:1-{e}"))
        }
        (Some(s), Some(e)) => {
            if s == 0 || e < s {
                return Err(CraftoriaError::validation(
                    "INVALID_LINE_RANGE",
                    "start_line must be >= 1 and end_line >= start_line",
                ));
            }
            Ok(format!("{trimmed}:{s}-{e}"))
        }
    }
}

/// Validate UTF-8 text (rejecting binary NUL bytes) and extract an optional 1-based inclusive line range.
pub fn extract_utf8_text_and_lines(
    bytes: &[u8],
    rel_path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String> {
    if bytes.contains(&0) {
        return Err(CraftoriaError::validation(
            "NON_UTF8_FILE",
            format!("'{rel_path}' appears to be binary and is not valid UTF-8 text"),
        ));
    }
    let full_text = std::str::from_utf8(bytes).map_err(|_| {
        CraftoriaError::validation(
            "NON_UTF8_FILE",
            format!("'{rel_path}' is not valid UTF-8 text"),
        )
    })?;

    if start_line.is_none() && end_line.is_none() {
        return Ok(full_text.to_string());
    }

    let start = start_line.unwrap_or(1);
    let end = end_line.unwrap_or(usize::MAX);
    if start == 0 || end == 0 || end < start {
        return Err(CraftoriaError::validation(
            "INVALID_LINE_RANGE",
            "start_line and end_line must be >= 1 and end_line >= start_line",
        ));
    }
    Ok(full_text
        .lines()
        .enumerate()
        .filter_map(|(idx, line)| {
            let line_no = idx + 1;
            if line_no >= start && line_no <= end {
                Some(line)
            } else {
                None
            }
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// File snippet resolved for `G6` file context references in `A4`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileContextSnippet {
    pub workspace_id: String,
    pub relative_path: String,
    pub content: String,
    pub truncated: bool,
    pub start_line: Option<usize>,
    pub end_line: Option<usize>,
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

    async fn read_file_reference_range(
        &self,
        workspace_id: &str,
        relative_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        max_bytes: usize,
    ) -> Result<FileContextSnippet> {
        let mut snippet = self
            .read_file_reference(workspace_id, relative_path, max_bytes)
            .await?;
        snippet.start_line = start_line;
        snippet.end_line = end_line;
        Ok(snippet)
    }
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
        let spec = parse_file_reference_spec(relative_path)?;
        self.read_file_reference_range(
            workspace_id,
            &spec.path,
            spec.start_line,
            spec.end_line,
            max_bytes,
        )
        .await
    }

    async fn read_file_reference_range(
        &self,
        workspace_id: &str,
        relative_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        max_bytes: usize,
    ) -> Result<FileContextSnippet> {
        if let Some(s) = start_line
            && s == 0
        {
            return Err(CraftoriaError::validation(
                "INVALID_LINE_RANGE",
                "start_line must be >= 1",
            ));
        }
        if let (Some(s), Some(e)) = (start_line, end_line)
            && e < s
        {
            return Err(CraftoriaError::validation(
                "INVALID_LINE_RANGE",
                "end_line must be >= start_line",
            ));
        }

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
        let meta = tokio::fs::metadata(&safe_path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CraftoriaError::not_found(
                    "FILE_NOT_FOUND",
                    format!("file not found: {relative_path}"),
                )
            } else {
                CraftoriaError::Internal(format!("failed to stat file reference: {e}"))
            }
        })?;
        if meta.is_dir() {
            return Err(CraftoriaError::validation(
                "PATH_IS_DIRECTORY",
                format!("'{relative_path}' is a directory, not a file"),
            ));
        }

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

        let selected = extract_utf8_text_and_lines(&bytes, relative_path, start_line, end_line)?;

        let cap = max_bytes.max(1);
        let (content, truncated) = if selected.len() > cap {
            let mut idx = cap;
            while idx > 0 && !selected.is_char_boundary(idx) {
                idx -= 1;
            }
            (selected[..idx].to_string(), true)
        } else {
            (selected, false)
        };

        let display_rel = match (start_line, end_line) {
            (Some(s), Some(e)) => format!("{relative_path}:{s}-{e}"),
            (Some(s), None) => format!("{relative_path}:{s}-"),
            (None, Some(e)) => format!("{relative_path}:1-{e}"),
            (None, None) => relative_path.to_string(),
        };

        Ok(FileContextSnippet {
            workspace_id: workspace_id.to_string(),
            relative_path: display_rel,
            content,
            truncated,
            start_line,
            end_line,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format_file_reference_specs() {
        let bare = parse_file_reference_spec("src/lib.rs").expect("bare path");
        assert_eq!(bare.path, "src/lib.rs");
        assert_eq!(bare.start_line, None);
        assert_eq!(bare.end_line, None);

        let colon_range = parse_file_reference_spec("src/main.rs:10-25").expect("colon range");
        assert_eq!(colon_range.path, "src/main.rs");
        assert_eq!(colon_range.start_line, Some(10));
        assert_eq!(colon_range.end_line, Some(25));

        let single = parse_file_reference_spec("src/main.rs:7").expect("single line");
        assert_eq!(single.start_line, Some(7));
        assert_eq!(single.end_line, Some(7));

        let github_style = parse_file_reference_spec("src/mod.rs#L3-L9").expect("#L range");
        assert_eq!(github_style.path, "src/mod.rs");
        assert_eq!(github_style.start_line, Some(3));
        assert_eq!(github_style.end_line, Some(9));

        assert!(parse_file_reference_spec("   ").is_err());
        assert!(parse_file_reference_spec("src/main.rs:0-5").is_err());
        assert!(parse_file_reference_spec("src/main.rs:10-4").is_err());

        assert_eq!(
            format_file_reference_spec("src/a.rs", None, None).unwrap(),
            "src/a.rs"
        );
        assert_eq!(
            format_file_reference_spec("src/a.rs", Some(4), None).unwrap(),
            "src/a.rs:4-4"
        );
        assert_eq!(
            format_file_reference_spec("src/a.rs", None, Some(3)).unwrap(),
            "src/a.rs:1-3"
        );
        assert_eq!(
            format_file_reference_spec("src/a.rs", Some(2), Some(8)).unwrap(),
            "src/a.rs:2-8"
        );
        assert!(format_file_reference_spec("src/a.rs", Some(9), Some(2)).is_err());
    }

    #[test]
    fn extract_utf8_text_and_lines_validates_text_and_bounds() {
        let bytes = b"alpha\nbeta\ngamma\ndelta\n";
        let full = extract_utf8_text_and_lines(bytes, "sample.txt", None, None).unwrap();
        assert_eq!(full, "alpha\nbeta\ngamma\ndelta\n");

        let slice = extract_utf8_text_and_lines(bytes, "sample.txt", Some(2), Some(3)).unwrap();
        assert_eq!(slice, "beta\ngamma");

        let nul_err = extract_utf8_text_and_lines(b"ab\0cd", "bin.dat", None, None).unwrap_err();
        assert!(matches!(nul_err, CraftoriaError::Validation { .. }));

        let utf8_err =
            extract_utf8_text_and_lines(&[0xff, 0xfe], "bad.txt", None, None).unwrap_err();
        assert!(matches!(utf8_err, CraftoriaError::Validation { .. }));

        let bad_bounds =
            extract_utf8_text_and_lines(bytes, "sample.txt", Some(5), Some(2)).unwrap_err();
        assert!(matches!(bad_bounds, CraftoriaError::Validation { .. }));
    }
}
