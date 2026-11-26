use std::collections::BTreeSet;

use sha2::{Digest, Sha256};

use crate::core::{parse_utc_timestamp, CraftoriaError};
use crate::security::SecretRedactor;

use super::model::SecretHandlingPolicy;

pub const MAX_MEMORY_CONTENT_BYTES: usize = 32 * 1024;
pub const MAX_MEMORY_TAGS: usize = 32;
pub const MAX_MEMORY_TAG_LEN: usize = 64;

/// Trims and validates memory text before redaction and storage.
pub fn normalize_content(raw: &str) -> Result<String, CraftoriaError> {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Err(CraftoriaError::validation_field(
            "EMPTY_MEMORY_CONTENT",
            "content",
            "memory content cannot be empty",
            "Memory content must not be empty.",
        ));
    }
    if trimmed.len() > MAX_MEMORY_CONTENT_BYTES {
        return Err(CraftoriaError::validation_field(
            "MEMORY_CONTENT_TOO_LARGE",
            "content",
            format!("memory content exceeds {MAX_MEMORY_CONTENT_BYTES} bytes"),
            "Memory content exceeds maximum allowed size.",
        ));
    }
    if trimmed.contains('\0') {
        return Err(CraftoriaError::validation_field(
            "INVALID_MEMORY_CONTENT",
            "content",
            "memory content must not contain NUL bytes",
            "Memory content contains invalid control characters.",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Normalizes, deduplicates, and validates memory tags.
pub fn normalize_tags(tags: &[String]) -> Result<Vec<String>, CraftoriaError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(tags.len());

    for raw_tag in tags {
        let tag = raw_tag.trim().to_lowercase();
        if tag.is_empty() {
            continue;
        }
        if tag.len() > MAX_MEMORY_TAG_LEN || tag.chars().any(|c| c.is_control()) {
            return Err(CraftoriaError::validation_field(
                "INVALID_MEMORY_TAG",
                "tags",
                format!("each tag must be <= {MAX_MEMORY_TAG_LEN} non-control characters"),
                "One or more memory tags are invalid.",
            ));
        }
        if seen.insert(tag.clone()) {
            out.push(tag);
        }
    }

    if out.len() > MAX_MEMORY_TAGS {
        return Err(CraftoriaError::validation_field(
            "TOO_MANY_MEMORY_TAGS",
            "tags",
            format!("at most {MAX_MEMORY_TAGS} tags are allowed"),
            "Too many tags supplied.",
        ));
    }

    Ok(out)
}

/// Computes a deterministic SHA-256 hash over whitespace-collapsed lowercase text
/// for same-scope memory deduplication (`B6`).
pub fn compute_content_hash(content: &str) -> String {
    let collapsed = content
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let digest = Sha256::digest(collapsed.as_bytes());
    hex::encode(digest)
}

/// Enforces `I4` secret scrubbing or rejection before persisting any memory content.
pub fn apply_secret_policy(
    redactor: &SecretRedactor,
    content: &str,
    policy: SecretHandlingPolicy,
) -> Result<(String, bool), CraftoriaError> {
    let res = redactor.redact(content);
    if res.was_redacted && policy == SecretHandlingPolicy::Reject {
        return Err(CraftoriaError::validation_field(
            "SECRET_DETECTED",
            "content",
            "memory content contains secrets or credentials and cannot be persisted",
            "Secret material is not allowed in memory content.",
        ));
    }
    Ok((res.redacted, res.was_redacted))
}

/// Validates and canonicalizes an optional `expires_at` timestamp to UTC RFC3339 millis.
pub fn validate_optional_expires_at(
    expires_at: Option<&str>,
) -> Result<Option<String>, CraftoriaError> {
    match expires_at {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let dt = parse_utc_timestamp(trimmed)?;
            Ok(Some(
                dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_content_and_computes_whitespace_invariant_hash() {
        let a = normalize_content("  Use\r\nSQLite   WAL  ").unwrap();
        let b = normalize_content("use sqlite\nwal").unwrap();
        assert_eq!(a, "Use\nSQLite   WAL");
        assert_eq!(compute_content_hash(&a), compute_content_hash(&b));
    }

    #[test]
    fn rejects_empty_nul_and_oversized_content() {
        assert!(normalize_content("   \t\n ").is_err());
        assert!(normalize_content("bad\0text").is_err());
        assert!(normalize_content(&"x".repeat(MAX_MEMORY_CONTENT_BYTES + 1)).is_err());
    }

    #[test]
    fn normalizes_and_deduplicates_tags() {
        let tags = vec![
            " Rust ".to_owned(),
            "rust".to_owned(),
            "".to_owned(),
            "SQLite".to_owned(),
        ];
        assert_eq!(normalize_tags(&tags).unwrap(), vec!["rust", "sqlite"]);
    }
}
