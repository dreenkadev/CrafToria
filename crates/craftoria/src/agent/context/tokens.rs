use crate::providers::ProviderMessage;
use crate::tools::ToolSpecForModel;

/// Conservative token estimator for heterogeneous providers (~4 chars/token + framing).
pub fn estimate_text_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.len().div_ceil(4)
}

pub fn estimate_message_tokens(msg: &ProviderMessage) -> usize {
    let mut tokens = 6 + estimate_text_tokens(&msg.content);
    for tc in &msg.tool_calls {
        let args = serde_json::to_string(&tc.arguments).unwrap_or_default();
        tokens += 8 + estimate_text_tokens(&tc.name) + estimate_text_tokens(&args);
    }
    tokens
}

pub fn estimate_tools_tokens(tools: &[ToolSpecForModel]) -> usize {
    tools
        .iter()
        .map(|t| {
            let schema = serde_json::to_string(&t.parameters_schema).unwrap_or_default();
            10 + estimate_text_tokens(&t.name)
                + estimate_text_tokens(&t.description)
                + estimate_text_tokens(&schema)
        })
        .sum()
}

pub fn truncate_text_to_tokens(text: &str, max_tokens: usize) -> (String, bool) {
    let max_bytes = max_tokens.saturating_mul(4);
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let notice = "\n[TRUNCATED TO FIT CONTEXT BUDGET]";
    let keep_bytes = max_bytes.saturating_sub(notice.len());
    let mut end = keep_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}{}", &text[..end], notice), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_truncation_preserves_multibyte_boundaries() {
        let input = "こんにちは世界".repeat(20);
        let (truncated, was_trunc) = truncate_text_to_tokens(&input, 12);
        assert!(was_trunc);
        assert!(truncated.contains("[TRUNCATED TO FIT CONTEXT BUDGET]"));
        assert!(truncated.is_char_boundary(truncated.len()));
    }
}
