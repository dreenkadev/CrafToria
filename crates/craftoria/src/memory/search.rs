use serde::{Deserialize, Serialize};

use crate::core::CraftoriaError;

use super::model::{MemoryScope, MemorySearchQuery, SearchMatchMode};

const CURSOR_PREFIX: &str = "mcur_";

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "but", "by", "can", "could", "do", "does", "for",
    "from", "had", "has", "have", "he", "her", "here", "his", "how", "i", "if", "in", "into", "is",
    "it", "its", "just", "me", "my", "no", "not", "of", "on", "or", "our", "please", "she",
    "should", "so", "some", "that", "the", "their", "them", "then", "there", "these", "they",
    "this", "to", "up", "us", "was", "we", "were", "what", "when", "where", "which", "who", "why",
    "will", "with", "would", "you", "your",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum MemoryCursor {
    Recent {
        updated_at: String,
        id: String,
    },
    Ranked {
        score_bits: u64,
        updated_at: String,
        id: String,
    },
}

impl MemoryCursor {
    pub fn encode(&self) -> Result<String, CraftoriaError> {
        let json = serde_json::to_vec(self)
            .map_err(|e| CraftoriaError::Internal(format!("cursor encode failed: {e}")))?;
        Ok(format!("{CURSOR_PREFIX}{}", hex::encode(json)))
    }

    pub fn decode(raw: &str) -> Result<Self, CraftoriaError> {
        let hex_part =
            raw.strip_prefix(CURSOR_PREFIX)
                .ok_or_else(|| CraftoriaError::BadRequest {
                    code: "INVALID_CURSOR",
                    message: "Malformed pagination cursor.".to_owned(),
                })?;
        let bytes = hex::decode(hex_part).map_err(|_| CraftoriaError::BadRequest {
            code: "INVALID_CURSOR",
            message: "Malformed pagination cursor.".to_owned(),
        })?;
        serde_json::from_slice(&bytes).map_err(|_| CraftoriaError::BadRequest {
            code: "INVALID_CURSOR",
            message: "Malformed pagination cursor.".to_owned(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct NormalizedSearchQuery {
    pub scope: MemoryScope,
    pub fts_match_expr: Option<String>,
    pub tags: Vec<String>,
    pub include_expired: bool,
    pub include_superseded: bool,
    pub include_untrusted: bool,
    pub cursor: Option<MemoryCursor>,
    pub limit: usize,
}

impl NormalizedSearchQuery {
    pub fn from_raw(
        raw: MemorySearchQuery,
        default_limit: usize,
        max_limit: usize,
    ) -> Result<Self, CraftoriaError> {
        raw.scope.validate()?;

        let limit = if raw.limit == 0 {
            default_limit
        } else if raw.limit > max_limit {
            return Err(CraftoriaError::BadRequest {
                code: "INVALID_LIMIT",
                message: format!("limit must be between 1 and {max_limit}."),
            });
        } else {
            raw.limit
        };

        let fts_match_expr = raw
            .q
            .as_deref()
            .and_then(|q| sanitize_fts5_query(q, raw.match_mode));

        let cursor = match raw.cursor.as_deref() {
            None => None,
            Some(c) if c.trim().is_empty() => None,
            Some(c) => {
                let parsed = MemoryCursor::decode(c.trim())?;
                match (&fts_match_expr, &parsed) {
                    (Some(_), MemoryCursor::Ranked { .. })
                    | (None, MemoryCursor::Recent { .. }) => Some(parsed),
                    _ => {
                        return Err(CraftoriaError::BadRequest {
                            code: "INVALID_CURSOR",
                            message: "Pagination cursor does not match the current query mode."
                                .to_owned(),
                        });
                    }
                }
            }
        };

        let tags = super::curation::normalize_tags(&raw.tags)?;

        Ok(Self {
            scope: raw.scope,
            fts_match_expr,
            tags,
            include_expired: raw.include_expired,
            include_superseded: raw.include_superseded,
            include_untrusted: raw.include_untrusted,
            cursor,
            limit,
        })
    }
}

/// Converts arbitrary user/prompt input into a safe SQLite FTS5 `MATCH` expression.
///
/// Strips FTS5 syntax operators (`AND`, `OR`, `NOT`, `NEAR`, `:`, `*`, `^`, parens)
/// by extracting alphanumeric token runs and quoting each token with prefix matching,
/// guaranteeing raw queries can never raise an FTS5 syntax error.
pub fn sanitize_fts5_query(raw: &str, mode: SearchMatchMode) -> Option<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();

    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            push_unique_token(&mut tokens, std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        push_unique_token(&mut tokens, current);
    }

    if tokens.is_empty() {
        return None;
    }

    let selected = match mode {
        SearchMatchMode::AllTerms => tokens.into_iter().take(16).collect::<Vec<_>>(),
        SearchMatchMode::AnyTermRanked => {
            let filtered: Vec<String> = tokens
                .iter()
                .filter(|t| t.len() >= 2 && !STOP_WORDS.contains(&t.as_str()))
                .cloned()
                .collect();
            if filtered.is_empty() {
                tokens.into_iter().take(8).collect()
            } else {
                filtered.into_iter().take(12).collect()
            }
        }
    };

    let joiner = match mode {
        SearchMatchMode::AllTerms => " AND ",
        SearchMatchMode::AnyTermRanked => " OR ",
    };

    let expr = selected
        .into_iter()
        .map(|tok| {
            let escaped = tok.replace('"', "\"\"");
            if escaped.chars().count() >= 2 {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(joiner);

    Some(expr)
}

fn push_unique_token(tokens: &mut Vec<String>, token: String) {
    if !tokens.contains(&token) {
        tokens.push(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_fts5_operators_and_punctuation() {
        let expr = sanitize_fts5_query(
            r#"foo:bar OR (unclosed "quote" NEAR * ^ rust-2021"#,
            SearchMatchMode::AllTerms,
        )
        .unwrap();
        assert_eq!(
            expr,
            r#""foo"* AND "bar"* AND "or"* AND "unclosed"* AND "quote"* AND "near"* AND "rust"* AND "2021"*"#
        );

        assert!(sanitize_fts5_query("*** --- ???", SearchMatchMode::AllTerms).is_none());
    }

    #[test]
    fn strips_stopwords_for_runtime_prompt_queries() {
        let expr = sanitize_fts5_query(
            "Please tell me how to configure sqlite wal",
            SearchMatchMode::AnyTermRanked,
        )
        .unwrap();
        assert!(!expr.contains("\"please\""));
        assert!(!expr.contains("\"how\""));
        assert!(expr.contains("\"sqlite\"*"));
        assert!(expr.contains("\"wal\"*"));
    }

    #[test]
    fn cursor_roundtrip_and_tamper_rejection() {
        let cur = MemoryCursor::Ranked {
            score_bits: 1.5_f64.to_bits(),
            updated_at: "2026-11-26T10:00:00.000Z".into(),
            id: "mem_1".into(),
        };
        let encoded = cur.encode().unwrap();
        let decoded = MemoryCursor::decode(&encoded).unwrap();
        match decoded {
            MemoryCursor::Ranked {
                score_bits,
                updated_at,
                id,
            } => {
                assert_eq!(f64::from_bits(score_bits), 1.5);
                assert_eq!(updated_at, "2026-11-26T10:00:00.000Z");
                assert_eq!(id, "mem_1");
            }
            _ => panic!("expected Ranked cursor"),
        }

        assert!(MemoryCursor::decode("bad_cursor").is_err());
        assert!(MemoryCursor::decode("mcur_zzzz").is_err());
    }
}
