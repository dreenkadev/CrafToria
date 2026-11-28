use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::core::error::{CraftoriaError, Result};
use crate::security::prompt_guard::contains_suspicious_override;
use crate::tools::registry::{ToolContext, ToolHandler, ToolHandlerOutput};
use crate::tools::ssrf::SsrfPolicy;

// ============================================================================
// D5 — Web Fetch (`web_fetch`)
// ============================================================================

pub struct WebFetchTool {
    pub ssrf: SsrfPolicy,
    pub default_max_bytes: usize,
    pub default_timeout_secs: u64,
}

impl WebFetchTool {
    pub fn new(ssrf: SsrfPolicy, default_max_bytes: usize, default_timeout_secs: u64) -> Self {
        Self {
            ssrf,
            default_max_bytes: default_max_bytes.max(1024),
            default_timeout_secs: default_timeout_secs.clamp(1, 120),
        }
    }
}

#[derive(Deserialize)]
struct WebFetchArgs {
    url: String,
    max_bytes: Option<usize>,
    timeout_secs: Option<u64>,
}

#[async_trait]
impl ToolHandler for WebFetchTool {
    fn name(&self) -> &str {
        "web_fetch"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: WebFetchArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;

        let max_bytes = parsed
            .max_bytes
            .unwrap_or(self.default_max_bytes)
            .clamp(256, 2 * 1024 * 1024);
        let timeout_secs = parsed
            .timeout_secs
            .unwrap_or(self.default_timeout_secs)
            .clamp(1, 120);

        let resp = self
            .ssrf
            .get_with_redirect_guard(
                &parsed.url,
                Duration::from_secs(timeout_secs),
                max_bytes,
                None,
            )
            .await?;

        if !is_textual_content_type(&resp.content_type) || resp.body.contains(&0) {
            return Err(CraftoriaError::validation(
                "UNSUPPORTED_CONTENT_TYPE",
                format!(
                    "web_fetch only extracts text/HTML/JSON content (received '{}')",
                    resp.content_type
                ),
            ));
        }

        let raw_text = String::from_utf8_lossy(&resp.body);
        let is_html = resp.content_type.to_ascii_lowercase().contains("html");
        let (title, extracted) = if is_html {
            extract_html_title_and_text(&raw_text)
        } else {
            (None, raw_text.into_owned())
        };

        let capped = cap_utf8(&extracted, max_bytes);
        let suspicious = contains_suspicious_override(&capped);

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "status": resp.status,
                "final_url": resp.final_url,
                "content_type": resp.content_type,
                "title": title,
                "byte_length": resp.body.len(),
                "untrusted_source": true,
                "suspicious_prompt_injection_detected": suspicious,
                "content": capped,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// D5 — Web Search (`web_search`)
// ============================================================================

pub struct WebSearchTool {
    pub ssrf: SsrfPolicy,
    pub provider: String,
    pub endpoint: Option<String>,
    pub timeout_secs: u64,
}

impl WebSearchTool {
    pub fn new(
        ssrf: SsrfPolicy,
        provider: impl Into<String>,
        endpoint: Option<String>,
        timeout_secs: u64,
    ) -> Self {
        Self {
            ssrf,
            provider: provider.into(),
            endpoint,
            timeout_secs: timeout_secs.clamp(1, 120),
        }
    }
}

#[derive(Deserialize)]
struct WebSearchArgs {
    query: String,
    max_results: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultItem {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[async_trait]
impl ToolHandler for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn is_builtin(&self) -> bool {
        true
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolHandlerOutput> {
        let parsed: WebSearchArgs = serde_json::from_value(args)
            .map_err(|e| CraftoriaError::validation("INVALID_TOOL_ARGS", e.to_string()))?;
        let query = parsed.query.trim();
        if query.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_TOOL_ARGS",
                "search query cannot be empty",
            ));
        }
        let max_results = parsed.max_results.unwrap_or(5).clamp(1, 20);
        let encoded_q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let timeout = Duration::from_secs(self.timeout_secs);

        let provider_lower = self.provider.trim().to_ascii_lowercase();
        let (request_url, headers) = match provider_lower.as_str() {
            "brave" => {
                let api_key = std::env::var("BRAVE_SEARCH_API_KEY").map_err(|_| {
                    CraftoriaError::ProviderUnavailable {
                        code: "SEARCH_PROVIDER_UNCONFIGURED",
                        message: "BRAVE_SEARCH_API_KEY environment variable is not set".to_string(),
                        retryable: false,
                    }
                })?;
                let base = self
                    .endpoint
                    .as_deref()
                    .unwrap_or("https://api.search.brave.com/res/v1/web/search");
                let sep = if base.contains('?') { '&' } else { '?' };
                let u = format!("{base}{sep}q={encoded_q}&count={max_results}");
                let mut hdrs = HeaderMap::new();
                hdrs.insert(
                    HeaderName::from_static("x-subscription-token"),
                    HeaderValue::from_str(&api_key).map_err(|e| {
                        CraftoriaError::Config(format!("invalid Brave API key header: {e}"))
                    })?,
                );
                hdrs.insert(
                    reqwest::header::ACCEPT,
                    HeaderValue::from_static("application/json"),
                );
                (u, Some(hdrs))
            }
            "searxng" => {
                let base = self.endpoint.as_deref().ok_or_else(|| {
                    CraftoriaError::ProviderUnavailable {
                        code: "SEARCH_PROVIDER_UNCONFIGURED",
                        message: "tools.search_endpoint is required for searxng provider"
                            .to_string(),
                        retryable: false,
                    }
                })?;
                let base_trimmed = base.trim_end_matches('/');
                let u = format!("{base_trimmed}/search?q={encoded_q}&format=json");
                (u, None)
            }
            _ => {
                // Default: DuckDuckGo HTML or custom test search endpoint (`tools.search_endpoint`).
                let base = self
                    .endpoint
                    .as_deref()
                    .unwrap_or("https://html.duckduckgo.com/html/");
                let sep = if base.contains('?') { '&' } else { '?' };
                let u = format!("{base}{sep}q={encoded_q}");
                (u, None)
            }
        };

        let resp = self
            .ssrf
            .get_with_redirect_guard(&request_url, timeout, 1024 * 1024, headers.as_ref())
            .await?;

        if resp.status >= 400 {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "SEARCH_PROVIDER_ERROR",
                message: format!(
                    "search provider '{}' returned HTTP {}",
                    self.provider, resp.status
                ),
                retryable: resp.status >= 500 || resp.status == 429,
            });
        }

        let body_str = String::from_utf8_lossy(&resp.body);
        let results = if resp.content_type.to_ascii_lowercase().contains("json")
            || body_str.trim_start().starts_with('{')
        {
            parse_json_search_results(&body_str, max_results)
        } else {
            parse_duckduckgo_html_results(&body_str, max_results)
        };

        let serialized_results =
            serde_json::to_string(&results).unwrap_or_else(|_| "[]".to_string());
        let suspicious = contains_suspicious_override(&serialized_results);

        Ok(ToolHandlerOutput::text(
            serde_json::json!({
                "query": query,
                "provider": self.provider,
                "result_count": results.len(),
                "untrusted_source": true,
                "suspicious_prompt_injection_detected": suspicious,
                "results": results,
            })
            .to_string(),
        ))
    }
}

// ============================================================================
// HTML extraction & search result parsing helpers
// ============================================================================

fn is_textual_content_type(ct: &str) -> bool {
    let lower = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    lower.is_empty()
        || lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/json"
                | "application/ld+json"
                | "application/xml"
                | "application/xhtml+xml"
                | "application/javascript"
                | "application/x-javascript"
                | "application/rss+xml"
                | "application/atom+xml"
        )
        || lower.ends_with("+json")
        || lower.ends_with("+xml")
}

pub(crate) fn extract_html_title_and_text(html: &str) -> (Option<String>, String) {
    static TITLE_RE: OnceLock<regex::Regex> = OnceLock::new();
    static STRIP_BLOCKS_RE: OnceLock<regex::Regex> = OnceLock::new();
    static COMMENTS_RE: OnceLock<regex::Regex> = OnceLock::new();
    static BLOCK_BREAK_RE: OnceLock<regex::Regex> = OnceLock::new();
    static ANY_TAG_RE: OnceLock<regex::Regex> = OnceLock::new();

    let title = TITLE_RE
        .get_or_init(|| {
            regex::Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("valid title regex")
        })
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| {
            decode_html_entities(&strip_tags(m.as_str()))
                .trim()
                .to_string()
        })
        .filter(|t| !t.is_empty());

    let no_blocks = STRIP_BLOCKS_RE
        .get_or_init(|| {
            regex::Regex::new(
                r"(?is)<(?:script|style|noscript|svg)[^>]*>.*?</(?:script|style|noscript|svg)>",
            )
            .expect("valid strip blocks regex")
        })
        .replace_all(html, "\n");
    let no_comments = COMMENTS_RE
        .get_or_init(|| regex::Regex::new(r"(?s)<!--.*?-->").expect("valid comment regex"))
        .replace_all(&no_blocks, " ");
    let with_breaks = BLOCK_BREAK_RE
        .get_or_init(|| {
            regex::Regex::new(r"(?i)</?(?:p|div|br|li|h[1-6]|tr|section|article|header|footer|blockquote|pre)[^>]*>")
                .expect("valid block break regex")
        })
        .replace_all(&no_comments, "\n");
    let plain = ANY_TAG_RE
        .get_or_init(|| regex::Regex::new(r"(?s)<[^>]+>").expect("valid tag regex"))
        .replace_all(&with_breaks, " ");

    let decoded = decode_html_entities(&plain);
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    (title, lines.join("\n"))
}

fn strip_tags(raw: &str) -> String {
    static TAG_RE: OnceLock<regex::Regex> = OnceLock::new();
    TAG_RE
        .get_or_init(|| regex::Regex::new(r"(?s)<[^>]+>").expect("valid tag regex"))
        .replace_all(raw, " ")
        .into_owned()
}

fn decode_html_entities(input: &str) -> String {
    let mut s = input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    static DEC_ENTITY_RE: OnceLock<regex::Regex> = OnceLock::new();
    let dec_re = DEC_ENTITY_RE
        .get_or_init(|| regex::Regex::new(r"&#([0-9]{1,7});").expect("valid dec entity regex"));
    s = dec_re
        .replace_all(&s, |caps: &regex::Captures| {
            caps.get(1)
                .and_then(|m| m.as_str().parse::<u32>().ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned();

    static HEX_ENTITY_RE: OnceLock<regex::Regex> = OnceLock::new();
    let hex_re = HEX_ENTITY_RE.get_or_init(|| {
        regex::Regex::new(r"&#[xX]([0-9a-fA-F]{1,6});").expect("valid hex entity regex")
    });
    hex_re
        .replace_all(&s, |caps: &regex::Captures| {
            caps.get(1)
                .and_then(|m| u32::from_str_radix(m.as_str(), 16).ok())
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned()
}

fn parse_json_search_results(body: &str, max_results: usize) -> Vec<SearchResultItem> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .or_else(|| {
            val.get("web")
                .and_then(|w| w.get("results"))
                .and_then(|v| v.as_array())
        })
        .or_else(|| val.get("items").and_then(|v| v.as_array()));

    let Some(items) = arr else {
        return Vec::new();
    };

    items
        .iter()
        .take(max_results)
        .filter_map(|item| {
            let url = item.get("url").and_then(|v| v.as_str())?.trim().to_string();
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(&url)
                .trim()
                .to_string();
            let snippet = item
                .get("content")
                .or_else(|| item.get("snippet"))
                .or_else(|| item.get("description"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(SearchResultItem {
                title,
                url,
                snippet,
            })
        })
        .collect()
}

fn parse_duckduckgo_html_results(html: &str, max_results: usize) -> Vec<SearchResultItem> {
    static LINK_RE: OnceLock<regex::Regex> = OnceLock::new();
    static SNIPPET_RE: OnceLock<regex::Regex> = OnceLock::new();

    let link_re = LINK_RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?is)<a[^>]*class="[^"]*result__a[^"]*"[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#,
        )
        .expect("valid ddg link regex")
    });
    let snippet_re = SNIPPET_RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?is)<(?:a|div)[^>]*class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</(?:a|div)>"#,
        )
        .expect("valid ddg snippet regex")
    });

    let links: Vec<_> = link_re.captures_iter(html).collect();
    let snippets: Vec<String> = snippet_re
        .captures_iter(html)
        .map(|c| {
            decode_html_entities(&strip_tags(c.get(1).map(|m| m.as_str()).unwrap_or("")))
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();

    links
        .into_iter()
        .enumerate()
        .take(max_results)
        .map(|(idx, cap)| {
            let raw_href = decode_html_entities(cap.get(1).map(|m| m.as_str()).unwrap_or(""));
            let url = unwrap_ddg_redirect(&raw_href);
            let title =
                decode_html_entities(&strip_tags(cap.get(2).map(|m| m.as_str()).unwrap_or("")))
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
            let snippet = snippets.get(idx).cloned().unwrap_or_default();
            SearchResultItem {
                title,
                url,
                snippet,
            }
        })
        .collect()
}

fn unwrap_ddg_redirect(href: &str) -> String {
    let normalized = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    if let Ok(parsed) = Url::parse(&normalized)
        && parsed
            .host_str()
            .is_some_and(|h| h.ends_with("duckduckgo.com"))
    {
        for (k, v) in parsed.query_pairs() {
            if k == "uddg" && !v.is_empty() {
                return v.into_owned();
            }
        }
    }
    normalized
}

fn cap_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_extractor_strips_scripts_and_decodes_entities() {
        let html = r#"
            <html>
              <head><title>Test &amp; Title</title><script>alert('x')</script></head>
              <body>
                <style>.hide{display:none}</style>
                <h1>Hello World</h1>
                <p>Line &lt;1&gt; &amp; &quot;2&quot;</p>
              </body>
            </html>
        "#;
        let (title, text) = extract_html_title_and_text(html);
        assert_eq!(title.as_deref(), Some("Test & Title"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("display:none"));
        assert!(text.contains("Hello World"));
        assert!(text.contains("Line <1> & \"2\""));
    }

    #[test]
    fn duckduckgo_parser_extracts_results_and_unwraps_uddg() {
        let html = r#"
            <div class="result">
              <a class="result__a" href="https://duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2F">Rust &amp; Friends</a>
              <a class="result__snippet">Systems programming language.</a>
            </div>
        "#;
        let items = parse_duckduckgo_html_results(html, 5);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Rust & Friends");
        assert_eq!(items[0].url, "https://rust-lang.org/");
        assert_eq!(items[0].snippet, "Systems programming language.");
    }
}
