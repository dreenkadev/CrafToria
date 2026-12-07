use std::path::{Component, Path, PathBuf};

use crate::core::error::{CraftoriaError, Result};

/// Canonicalize a requested relative path against a workspace root (`I6`),
/// rejecting `../` traversal, symlink escapes, and protected system/Craftoria paths.
pub fn canonicalize_in_workspace(
    workspace_root: &Path,
    requested_rel: &str,
    allow_nonexistent_leaf: bool,
) -> Result<PathBuf> {
    if requested_rel.contains('\0') {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            "null byte in path is forbidden",
        ));
    }
    if requested_rel.is_empty() {
        return canonicalize_existing_root(workspace_root);
    }

    // Reject Windows-style backslash traversal or root prefixes even on Unix hosts (`..\`, `\\server\...`).
    if requested_rel.starts_with('\\')
        || requested_rel
            .split(['/', '\\'])
            .any(|seg| seg == ".." || seg.contains(':'))
    {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            format!("path '{requested_rel}' escapes workspace boundary"),
        ));
    }

    let req_path = Path::new(requested_rel);
    if req_path.is_absolute() {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            format!("absolute path '{requested_rel}' is outside workspace boundary"),
        ));
    }

    for comp in req_path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {
                return Err(CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    format!("disallowed path component in '{requested_rel}'"),
                ));
            }
            _ => {}
        }
    }

    let canonical_root = canonicalize_existing_root(workspace_root)?;
    let joined = canonical_root.join(req_path);

    let resolved = if joined.exists() {
        std::fs::canonicalize(&joined).map_err(|e| {
            CraftoriaError::Internal(format!("failed to canonicalize target path: {e}"))
        })?
    } else {
        // Reject dangling symlinks that point outside the workspace boundary.
        if let Ok(meta) = std::fs::symlink_metadata(&joined)
            && meta.file_type().is_symlink()
            && let Ok(target) = std::fs::read_link(&joined)
        {
            if target.is_absolute() {
                let normalized = lexically_normalize(&target);
                if !normalized.starts_with(&canonical_root)
                    || is_protected_path(&normalized, &canonical_root)
                {
                    return Err(CraftoriaError::forbidden(
                        "WORKSPACE_BOUNDARY_VIOLATION",
                        format!("dangling symlink '{requested_rel}' targets outside workspace"),
                    ));
                }
            } else if let Some(parent) = joined.parent()
                && let Ok(canon_parent) = std::fs::canonicalize(parent)
            {
                let normalized = lexically_normalize(&canon_parent.join(&target));
                if !normalized.starts_with(&canonical_root)
                    || is_protected_path(&normalized, &canonical_root)
                {
                    return Err(CraftoriaError::forbidden(
                        "WORKSPACE_BOUNDARY_VIOLATION",
                        format!("dangling symlink '{requested_rel}' escapes workspace"),
                    ));
                }
            }
        }
        if allow_nonexistent_leaf {
            resolve_via_nearest_existing_ancestor(&canonical_root, &joined, requested_rel)?
        } else {
            // Still check nearest existing ancestor so symlink escapes to non-existent targets
            // report WORKSPACE_BOUNDARY_VIOLATION rather than NOT_FOUND.
            let _ = resolve_via_nearest_existing_ancestor(&canonical_root, &joined, requested_rel)?;
            return Err(CraftoriaError::not_found(
                "FILE_NOT_FOUND",
                format!("path '{requested_rel}' does not exist in workspace"),
            ));
        }
    };

    if !resolved.starts_with(&canonical_root) {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            format!("path '{requested_rel}' escapes workspace root"),
        ));
    }

    if is_protected_path(&resolved, &canonical_root) {
        return Err(CraftoriaError::forbidden(
            "PROTECTED_PATH_VIOLATION",
            format!("path '{requested_rel}' targets a protected configuration or database file"),
        ));
    }

    Ok(resolved)
}

fn canonicalize_existing_root(root: &Path) -> Result<PathBuf> {
    std::fs::canonicalize(root).map_err(|e| {
        CraftoriaError::validation(
            "INVALID_WORKSPACE_PATH",
            format!(
                "workspace root '{}' cannot be resolved: {e}",
                root.display()
            ),
        )
    })
}

fn resolve_via_nearest_existing_ancestor(
    canonical_root: &Path,
    target: &Path,
    requested_rel: &str,
) -> Result<PathBuf> {
    let mut current = target.to_path_buf();
    let mut trailing = Vec::new();

    while !current.exists() {
        // Check whether a missing/dangling component is itself a symlink pointing outside workspace!
        if let Ok(meta) = std::fs::symlink_metadata(&current)
            && meta.file_type().is_symlink()
        {
            if let Ok(target) = std::fs::read_link(&current) {
                if target.is_absolute() {
                    let normalized = lexically_normalize(&target);
                    if !normalized.starts_with(canonical_root)
                        || is_protected_path(&normalized, canonical_root)
                    {
                        return Err(CraftoriaError::forbidden(
                            "WORKSPACE_BOUNDARY_VIOLATION",
                            format!(
                                "dangling symlink in path '{requested_rel}' targets outside workspace"
                            ),
                        ));
                    }
                } else if let Some(parent) = current.parent()
                    && let Ok(canon_parent) = std::fs::canonicalize(parent)
                {
                    let normalized = lexically_normalize(&canon_parent.join(&target));
                    if !normalized.starts_with(canonical_root)
                        || is_protected_path(&normalized, canonical_root)
                    {
                        return Err(CraftoriaError::forbidden(
                            "WORKSPACE_BOUNDARY_VIOLATION",
                            format!("dangling symlink in path '{requested_rel}' escapes workspace"),
                        ));
                    }
                } else {
                    return Err(CraftoriaError::forbidden(
                        "WORKSPACE_BOUNDARY_VIOLATION",
                        format!("unresolvable symlink in path '{requested_rel}'"),
                    ));
                }
            } else {
                return Err(CraftoriaError::forbidden(
                    "WORKSPACE_BOUNDARY_VIOLATION",
                    format!("unreadable symlink in path '{requested_rel}'"),
                ));
            }
        }
        let name = current.file_name().ok_or_else(|| {
            CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                format!("path '{requested_rel}' escapes workspace root"),
            )
        })?;
        if name == ".." {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                format!("path traversal '..' blocked in '{requested_rel}'"),
            ));
        }
        trailing.push(name.to_os_string());
        if !current.pop() {
            return Err(CraftoriaError::forbidden(
                "WORKSPACE_BOUNDARY_VIOLATION",
                format!("path '{requested_rel}' escapes workspace root"),
            ));
        }
    }

    let canonical_ancestor = std::fs::canonicalize(&current).map_err(|e| {
        CraftoriaError::Internal(format!("failed to canonicalize ancestor directory: {e}"))
    })?;

    if !canonical_ancestor.starts_with(canonical_root) {
        return Err(CraftoriaError::forbidden(
            "WORKSPACE_BOUNDARY_VIOLATION",
            format!("symlink or ancestor for '{requested_rel}' escapes workspace root"),
        ));
    }

    let mut rebuilt = canonical_ancestor;
    for seg in trailing.into_iter().rev() {
        rebuilt.push(seg);
    }
    Ok(rebuilt)
}

pub fn is_protected_path(resolved: &Path, canonical_root: &Path) -> bool {
    let rel = resolved.strip_prefix(canonical_root).unwrap_or(resolved);
    for comp in rel.components() {
        if let Component::Normal(s) = comp {
            let name = s.to_string_lossy();
            if name == ".craftoria"
                || name == "craftoria.db"
                || name == "craftoria.db-wal"
                || name == "craftoria.db-shm"
                || name == "secrets.vault"
                || name == "secrets.master.key"
                || name == ".ssh"
            {
                return true;
            }
        }
    }
    false
}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn canonicalize_blocks_traversal_and_protected_files_and_allows_nested_new_leaf() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();

        assert!(canonicalize_in_workspace(root, "../outside.txt", true).is_err());
        assert!(canonicalize_in_workspace(root, "/etc/passwd", false).is_err());
        assert!(canonicalize_in_workspace(root, "craftoria.db", true).is_err());
        assert!(canonicalize_in_workspace(root, ".ssh/id_rsa", true).is_err());

        let new_file = canonicalize_in_workspace(root, "src/new_dir/hello.rs", true).unwrap();
        assert!(new_file.ends_with("src/new_dir/hello.rs"));
    }
}
