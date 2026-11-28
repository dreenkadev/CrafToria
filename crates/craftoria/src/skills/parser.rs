use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::core::error::{CraftoriaError, Result};
use crate::skills::frontmatter::{YamlNode, YamlValue, split_and_parse_frontmatter};
use crate::skills::model::{
    ParsedSkillDocument, SkillPermissionRequest, SkillResourceEntry, SkillResourceKind,
    ValidationFinding, ValidationSeverity,
};

pub const DEFAULT_SKILL_VERSION: &str = "0.1.0";
pub const MAX_SKILL_DESCRIPTION_CHARS: usize = 2048;

#[derive(Debug, Clone)]
pub struct SkillParseFailure {
    pub findings: Vec<ValidationFinding>,
}

impl SkillParseFailure {
    pub fn into_error(self) -> CraftoriaError {
        let summary = self
            .findings
            .iter()
            .map(|f| match f.line {
                Some(line) => format!("line {line}: {}", f.message),
                None => f.message.clone(),
            })
            .collect::<Vec<_>>()
            .join("; ");
        CraftoriaError::Validation {
            code: "SKILL_VALIDATION_FAILED",
            message: format!("SKILL.md parse failed: {summary}"),
            details: serde_json::json!({
                "findings": self.findings,
            }),
        }
    }
}

/// Parse a `SKILL.md` UTF-8 document into a structured [`ParsedSkillDocument`] (`C1`).
pub fn parse_skill_markdown(
    raw_markdown: &str,
    max_bytes: usize,
) -> std::result::Result<ParsedSkillDocument, SkillParseFailure> {
    if raw_markdown.len() > max_bytes {
        return Err(SkillParseFailure {
            findings: vec![ValidationFinding {
                code: "SKILL_FILE_TOO_LARGE".to_string(),
                severity: ValidationSeverity::Error,
                field: None,
                line: Some(1),
                message: format!(
                    "SKILL.md size ({} bytes) exceeds maximum allowed ({max_bytes} bytes)",
                    raw_markdown.len()
                ),
            }],
        });
    }

    let (map, raw_body) =
        split_and_parse_frontmatter(raw_markdown).map_err(|e| SkillParseFailure {
            findings: vec![ValidationFinding {
                code: "INVALID_FRONTMATTER_YAML".to_string(),
                severity: ValidationSeverity::Error,
                field: None,
                line: Some(e.line),
                message: e.message,
            }],
        })?;

    let mut findings = Vec::new();

    let name = extract_required_string(&map, "name", &mut findings);
    if let Some(ref n) = name
        && !is_valid_skill_name(n)
    {
        let line = map.get("name").map(|node| node.line);
        findings.push(ValidationFinding {
            code: "INVALID_SKILL_NAME".to_string(),
            severity: ValidationSeverity::Error,
            field: Some("name".to_string()),
            line,
            message: format!(
                "skill name '{n}' must be 1..=128 ASCII alphanumeric/dash/underscore/dot characters starting with alphanumeric and containing no '..' or path separators"
            ),
        });
    }

    let description = extract_required_string(&map, "description", &mut findings);
    if let Some(ref desc) = description
        && desc.chars().count() > MAX_SKILL_DESCRIPTION_CHARS
    {
        let line = map.get("description").map(|node| node.line);
        findings.push(ValidationFinding {
            code: "DESCRIPTION_TOO_LONG".to_string(),
            severity: ValidationSeverity::Error,
            field: Some("description".to_string()),
            line,
            message: format!(
                "description exceeds maximum length of {MAX_SKILL_DESCRIPTION_CHARS} characters"
            ),
        });
    }

    let version = match map.get("version") {
        Some(node) => match as_nonempty_scalar(node) {
            Some(v) => {
                if !is_valid_semver(&v) {
                    findings.push(ValidationFinding {
                        code: "INVALID_SKILL_VERSION".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some("version".to_string()),
                        line: Some(node.line),
                        message: format!(
                            "version '{v}' must follow SemVer (MAJOR.MINOR.PATCH, e.g. 1.0.0)"
                        ),
                    });
                }
                Some(v)
            }
            None => {
                findings.push(ValidationFinding {
                    code: "INVALID_SKILL_VERSION".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("version".to_string()),
                    line: Some(node.line),
                    message: "version must be a non-empty SemVer string".to_string(),
                });
                None
            }
        },
        None => Some(DEFAULT_SKILL_VERSION.to_string()),
    };

    let category = match map.get("category") {
        Some(node) => match as_nonempty_scalar(node) {
            Some(c) => Some(c),
            None => {
                findings.push(ValidationFinding {
                    code: "INVALID_CATEGORY".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some("category".to_string()),
                    line: Some(node.line),
                    message: "category must be a non-empty string".to_string(),
                });
                None
            }
        },
        None => None,
    };

    let tags = extract_string_list(&map, "tags", &mut findings)
        .into_iter()
        .map(|t| t.to_lowercase())
        .collect::<Vec<_>>();
    let tags = dedup_preserving_order(tags);

    let triggers = dedup_preserving_order(extract_string_list(&map, "triggers", &mut findings));
    let dependencies =
        dedup_preserving_order(extract_string_list(&map, "dependencies", &mut findings));
    for dep in &dependencies {
        if !is_valid_skill_name(dep) {
            let line = map.get("dependencies").map(|n| n.line);
            findings.push(ValidationFinding {
                code: "INVALID_DEPENDENCY_NAME".to_string(),
                severity: ValidationSeverity::Error,
                field: Some("dependencies".to_string()),
                line,
                message: format!("dependency '{dep}' is not a valid skill identifier"),
            });
        }
    }

    let required_tools =
        dedup_preserving_order(extract_string_list(&map, "required_tools", &mut findings));
    let requested_permissions = extract_permissions(&map, &mut findings);

    let instructions = raw_body.trim().to_string();
    if instructions.is_empty() {
        findings.push(ValidationFinding {
            code: "MISSING_SKILL_BODY".to_string(),
            severity: ValidationSeverity::Error,
            field: Some("instructions".to_string()),
            line: None,
            message: "SKILL.md instructional Markdown body cannot be empty".to_string(),
        });
    }

    if findings
        .iter()
        .any(|f| f.severity == ValidationSeverity::Error)
    {
        return Err(SkillParseFailure { findings });
    }

    Ok(ParsedSkillDocument {
        name: name.expect("validated name"),
        description: description.expect("validated description"),
        version: version.unwrap_or_else(|| DEFAULT_SKILL_VERSION.to_string()),
        category,
        tags,
        triggers,
        dependencies,
        required_tools,
        requested_permissions,
        instructions,
        raw_markdown: raw_markdown.to_string(),
    })
}

/// Validate a skill identifier slug (`name`).
pub fn is_valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name == "." || name == ".." || name.contains("..") {
        return false;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Validate SemVer (`MAJOR.MINOR.PATCH[-prerelease][+build]`).
pub fn is_valid_semver(raw: &str) -> bool {
    let core_and_build = raw
        .split_once('+')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((raw, None));
    if let Some(build) = core_and_build.1
        && (build.is_empty()
            || !build
                .split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')))
    {
        return false;
    }
    let (core, pre) = core_and_build
        .0
        .split_once('-')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((core_and_build.0, None));
    if let Some(pre) = pre
        && (pre.is_empty()
            || !pre
                .split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')))
    {
        return false;
    }

    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part.chars().all(|c| c.is_ascii_digit())
            && !(part.len() > 1 && part.starts_with('0'))
    })
}

/// Truncate a description cleanly at UTF-8 char boundaries for Tier 1 progressive disclosure (`C3`).
pub fn truncate_tier1_description(description: &str, max_chars: usize) -> String {
    let compact: String = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let total = compact.chars().count();
    if total <= max_chars {
        return compact;
    }
    if max_chars <= 3 {
        return compact.chars().take(max_chars).collect();
    }
    let prefix: String = compact.chars().take(max_chars - 3).collect();
    format!("{prefix}...")
}

/// Canonicalize a path strictly inside `skill_dir`, blocking `..`, absolute paths, and symlink escapes.
pub fn resolve_in_skill_dir(
    skill_dir: &Path,
    relative_path: &str,
    allow_nonexistent_leaf: bool,
) -> Result<PathBuf> {
    if relative_path.trim().is_empty() {
        return Err(CraftoriaError::validation(
            "INVALID_SKILL_RESOURCE_PATH",
            "skill resource path cannot be empty",
        ));
    }

    let req = Path::new(relative_path);
    if req.is_absolute() {
        return Err(CraftoriaError::forbidden(
            "SKILL_PATH_ESCAPE",
            format!("absolute resource path '{relative_path}' is outside skill directory"),
        ));
    }

    for comp in req.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => {
                return Err(CraftoriaError::forbidden(
                    "SKILL_PATH_ESCAPE",
                    format!("disallowed path traversal in '{relative_path}'"),
                ));
            }
            _ => {}
        }
    }

    let canonical_root = std::fs::canonicalize(skill_dir).map_err(|e| {
        CraftoriaError::not_found(
            "SKILL_DIRECTORY_MISSING",
            format!(
                "skill directory '{}' cannot be resolved: {e}",
                skill_dir.display()
            ),
        )
    })?;

    let target = canonical_root.join(req);
    if target.exists() {
        let canonical = std::fs::canonicalize(&target).map_err(|e| {
            CraftoriaError::Internal(format!("failed to canonicalize skill resource: {e}"))
        })?;
        if !canonical.starts_with(&canonical_root) {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("resource '{relative_path}' escapes skill directory via symlink"),
            ));
        }
        Ok(canonical)
    } else if allow_nonexistent_leaf {
        let mut anc = target.clone();
        let mut tail = Vec::new();
        while !anc.exists() {
            let name = anc.file_name().ok_or_else(|| {
                CraftoriaError::forbidden("SKILL_PATH_ESCAPE", "invalid skill resource path")
            })?;
            tail.push(name.to_os_string());
            if !anc.pop() {
                return Err(CraftoriaError::forbidden(
                    "SKILL_PATH_ESCAPE",
                    "path escapes skill directory",
                ));
            }
        }
        let canon_anc = std::fs::canonicalize(&anc).map_err(|e| {
            CraftoriaError::Internal(format!("failed to canonicalize skill ancestor: {e}"))
        })?;
        if !canon_anc.starts_with(&canonical_root) {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("ancestor symlink for '{relative_path}' escapes skill directory"),
            ));
        }
        let mut rebuilt = canon_anc;
        for seg in tail.into_iter().rev() {
            rebuilt.push(seg);
        }
        Ok(rebuilt)
    } else {
        // Verify nearest existing ancestor before reporting FILE_NOT_FOUND so symlink escapes
        // targeting nonexistent paths still return SKILL_PATH_ESCAPE.
        let mut anc = target;
        while !anc.exists() {
            if !anc.pop() {
                break;
            }
        }
        if anc.exists()
            && let Ok(canon_anc) = std::fs::canonicalize(&anc)
            && !canon_anc.starts_with(&canonical_root)
        {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("resource '{relative_path}' escapes skill directory"),
            ));
        }
        Err(CraftoriaError::not_found(
            "SKILL_RESOURCE_NOT_FOUND",
            format!("resource '{relative_path}' does not exist in skill directory"),
        ))
    }
}

/// Inspect a skill directory on disk for auxiliary `references/`, `scripts/`, and `assets/` files
/// while rejecting any symlink pointing outside the skill directory (`C1`/`C3`/`C6`).
pub fn scan_skill_resources(skill_dir: &Path) -> Result<Vec<SkillResourceEntry>> {
    let canonical_root = std::fs::canonicalize(skill_dir).map_err(|e| {
        CraftoriaError::not_found(
            "SKILL_DIRECTORY_MISSING",
            format!(
                "skill directory '{}' cannot be resolved: {e}",
                skill_dir.display()
            ),
        )
    })?;

    let mut entries = Vec::new();
    for (subdir, kind) in [
        ("references", SkillResourceKind::Reference),
        ("scripts", SkillResourceKind::Script),
        ("assets", SkillResourceKind::Asset),
    ] {
        let dir = canonical_root.join(subdir);
        if !dir.exists() {
            continue;
        }
        let canonical_sub = std::fs::canonicalize(&dir)
            .map_err(|e| CraftoriaError::Internal(format!("failed to inspect '{subdir}': {e}")))?;
        if !canonical_sub.starts_with(&canonical_root) {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("subdirectory '{subdir}' escapes skill directory via symlink"),
            ));
        }
        collect_dir_recursive(&canonical_root, &canonical_sub, kind, &mut entries)?;
    }

    entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(entries)
}

fn collect_dir_recursive(
    canonical_root: &Path,
    dir: &Path,
    kind: SkillResourceKind,
    out: &mut Vec<SkillResourceEntry>,
) -> Result<()> {
    let read_dir = std::fs::read_dir(dir).map_err(|e| {
        CraftoriaError::Internal(format!(
            "failed to read skill directory '{}': {e}",
            dir.display()
        ))
    })?;

    for entry_res in read_dir {
        let entry = entry_res.map_err(|e| {
            CraftoriaError::Internal(format!("failed reading skill resource entry: {e}"))
        })?;
        let path = entry.path();
        let canonical = std::fs::canonicalize(&path).map_err(|e| {
            CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!("unresolvable skill resource '{}': {e}", path.display()),
            )
        })?;
        if !canonical.starts_with(canonical_root) {
            return Err(CraftoriaError::forbidden(
                "SKILL_PATH_ESCAPE",
                format!(
                    "symlinked resource '{}' escapes skill directory",
                    path.display()
                ),
            ));
        }

        let meta = std::fs::metadata(&canonical).map_err(|e| {
            CraftoriaError::Internal(format!(
                "failed to read metadata for '{}': {e}",
                path.display()
            ))
        })?;
        if meta.is_dir() {
            collect_dir_recursive(canonical_root, &canonical, kind.clone(), out)?;
        } else if meta.is_file() {
            let rel = canonical
                .strip_prefix(canonical_root)
                .map_err(|_| CraftoriaError::forbidden("SKILL_PATH_ESCAPE", "path outside root"))?;
            out.push(SkillResourceEntry {
                relative_path: rel.to_string_lossy().replace('\\', "/"),
                kind: kind.clone(),
                size_bytes: meta.len(),
            });
        }
    }
    Ok(())
}

fn extract_required_string(
    map: &BTreeMap<String, YamlNode>,
    key: &str,
    findings: &mut Vec<ValidationFinding>,
) -> Option<String> {
    match map.get(key) {
        None => {
            findings.push(ValidationFinding {
                code: "MISSING_REQUIRED_FIELD".to_string(),
                severity: ValidationSeverity::Error,
                field: Some(key.to_string()),
                line: None,
                message: format!("required frontmatter field '{key}' is missing"),
            });
            None
        }
        Some(node) => match as_nonempty_scalar(node) {
            Some(v) => Some(v),
            None => {
                findings.push(ValidationFinding {
                    code: "INVALID_FIELD_VALUE".to_string(),
                    severity: ValidationSeverity::Error,
                    field: Some(key.to_string()),
                    line: Some(node.line),
                    message: format!(
                        "required frontmatter field '{key}' must be a non-empty string"
                    ),
                });
                None
            }
        },
    }
}

fn extract_string_list(
    map: &BTreeMap<String, YamlNode>,
    key: &str,
    findings: &mut Vec<ValidationFinding>,
) -> Vec<String> {
    let Some(node) = map.get(key) else {
        return Vec::new();
    };
    match &node.value {
        YamlValue::Null => Vec::new(),
        YamlValue::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if let Some(s) = as_nonempty_scalar(item) {
                    out.push(s);
                } else {
                    findings.push(ValidationFinding {
                        code: "INVALID_LIST_ITEM".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some(key.to_string()),
                        line: Some(item.line),
                        message: format!("'{key}' list entries must be non-empty strings"),
                    });
                }
            }
            out
        }
        _ => {
            findings.push(ValidationFinding {
                code: "INVALID_FIELD_TYPE".to_string(),
                severity: ValidationSeverity::Error,
                field: Some(key.to_string()),
                line: Some(node.line),
                message: format!("'{key}' must be a YAML list of strings"),
            });
            Vec::new()
        }
    }
}

fn extract_permissions(
    map: &BTreeMap<String, YamlNode>,
    findings: &mut Vec<ValidationFinding>,
) -> SkillPermissionRequest {
    let Some(node) = map.get("requested_permissions") else {
        return SkillPermissionRequest::default();
    };
    match &node.value {
        YamlValue::Null => SkillPermissionRequest::default(),
        YamlValue::Sequence(items) => {
            let mut scopes = Vec::new();
            for item in items {
                if let Some(s) = as_nonempty_scalar(item) {
                    scopes.push(s);
                } else {
                    findings.push(ValidationFinding {
                        code: "INVALID_PERMISSION_ENTRY".to_string(),
                        severity: ValidationSeverity::Error,
                        field: Some("requested_permissions".to_string()),
                        line: Some(item.line),
                        message: "requested_permissions list entries must be non-empty strings"
                            .to_string(),
                    });
                }
            }
            SkillPermissionRequest {
                scopes: dedup_preserving_order(scopes),
                ..Default::default()
            }
        }
        YamlValue::Mapping(sub) => {
            let tools = dedup_preserving_order(extract_string_list(sub, "tools", findings));
            let scopes = dedup_preserving_order(extract_string_list(sub, "scopes", findings));
            let network = match sub.get("network") {
                Some(n) => match n.value {
                    YamlValue::Bool(b) => b,
                    _ => {
                        findings.push(ValidationFinding {
                            code: "INVALID_PERMISSION_FIELD".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("requested_permissions.network".to_string()),
                            line: Some(n.line),
                            message: "requested_permissions.network must be a boolean".to_string(),
                        });
                        false
                    }
                },
                None => false,
            };
            let elevated = match sub.get("elevated") {
                Some(n) => match n.value {
                    YamlValue::Bool(b) => b,
                    _ => {
                        findings.push(ValidationFinding {
                            code: "INVALID_PERMISSION_FIELD".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("requested_permissions.elevated".to_string()),
                            line: Some(n.line),
                            message: "requested_permissions.elevated must be a boolean".to_string(),
                        });
                        false
                    }
                },
                None => false,
            };
            let filesystem = match sub.get("filesystem") {
                Some(n) => match as_nonempty_scalar(n) {
                    Some(fs) => Some(fs),
                    None => {
                        findings.push(ValidationFinding {
                            code: "INVALID_PERMISSION_FIELD".to_string(),
                            severity: ValidationSeverity::Error,
                            field: Some("requested_permissions.filesystem".to_string()),
                            line: Some(n.line),
                            message: "requested_permissions.filesystem must be a string"
                                .to_string(),
                        });
                        None
                    }
                },
                None => None,
            };
            SkillPermissionRequest {
                tools,
                scopes,
                network,
                filesystem,
                elevated,
            }
        }
        _ => {
            findings.push(ValidationFinding {
                code: "INVALID_FIELD_TYPE".to_string(),
                severity: ValidationSeverity::Error,
                field: Some("requested_permissions".to_string()),
                line: Some(node.line),
                message: "requested_permissions must be a list or mapping".to_string(),
            });
            SkillPermissionRequest::default()
        }
    }
}

fn as_nonempty_scalar(node: &YamlNode) -> Option<String> {
    match &node.value {
        YamlValue::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => None,
    }
}

fn dedup_preserving_order(items: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}
