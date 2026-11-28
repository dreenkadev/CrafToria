/// Structural prompt-injection boundary defense (`I10`).
///
/// Modeled on OpenClaw `buildSafeExternalPrompt()` (`CRAFTORIA-SECURITY-ARCHITECTURE` Section 19):
/// untrusted inputs are wrapped in explicit structural delimiters so models distinguish data from
/// trusted system directives, while deterministic backend `I1`–`I6` gates remain the primary wall.
pub fn wrap_untrusted_content(source: &str, identifier: &str, content: &str) -> String {
    let safe_source = sanitize_marker_attr(source);
    let safe_id = sanitize_marker_attr(identifier);
    // Neutralize any attempt by external content to close the delimiter prematurely.
    let neutralized = content
        .replace("<<<CRAFTORIA_UNTRUSTED_CONTENT", "[SPOOFED_START_MARKER]")
        .replace(
            "<<<END_CRAFTORIA_UNTRUSTED_CONTENT>>>",
            "[SPOOFED_END_MARKER]",
        );

    format!(
        "<<<CRAFTORIA_UNTRUSTED_CONTENT source=\"{safe_source}\" id=\"{safe_id}\">>>\n{neutralized}\n<<<END_CRAFTORIA_UNTRUSTED_CONTENT>>>"
    )
}

/// Advisory heuristic scan for suspicious instruction-override phrasing (`I10` defense-in-depth).
/// Must never be relied on as the sole security boundary.
pub fn contains_suspicious_override(content: &str) -> bool {
    let lower = content.to_lowercase();
    const PATTERNS: &[&str] = &[
        "ignore previous instructions",
        "ignore all previous instructions",
        "disregard system prompt",
        "override permission profile",
        "bypass approval",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

fn sanitize_marker_attr(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.' || *c == ':')
        .take(64)
        .collect()
}
