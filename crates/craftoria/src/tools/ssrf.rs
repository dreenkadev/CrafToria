use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use reqwest::header::HeaderMap;
use url::Url;

use crate::core::error::{CraftoriaError, Result};

/// Post-DNS SSRF validation & IP-pinning guard (`SECURITY-ARCHITECTURE` §21.2, `D5`, `D6`, `D7`, `D8`).
#[derive(Debug, Clone)]
pub struct SsrfPolicy {
    pub allow_private_network: bool,
    pub max_redirects: usize,
    /// Optional deterministic DNS override map for offline security/integration tests.
    pub dns_overrides: HashMap<String, Vec<SocketAddr>>,
    /// When `true`, `dns_overrides` targets are exempt from private-IP blocking (used in unit/integration tests
    /// mapping mock domain names to local ephemeral servers while still testing literal private IP blocking).
    pub allow_overridden_private: bool,
}

impl Default for SsrfPolicy {
    fn default() -> Self {
        Self::strict()
    }
}

impl SsrfPolicy {
    pub fn strict() -> Self {
        Self {
            allow_private_network: false,
            max_redirects: 5,
            dns_overrides: HashMap::new(),
            allow_overridden_private: false,
        }
    }

    pub fn with_allow_private(allow_private_network: bool) -> Self {
        Self {
            allow_private_network,
            ..Self::strict()
        }
    }

    /// Resolve and validate an HTTP/HTTPS URL, returning pinned socket addresses for connect-time enforcement.
    pub async fn validate_and_resolve_url(&self, raw_url: &str) -> Result<PinnedTarget> {
        let parsed = Url::parse(raw_url.trim()).map_err(|e| {
            CraftoriaError::validation("INVALID_URL", format!("invalid URL '{raw_url}': {e}"))
        })?;

        match parsed.scheme() {
            "http" | "https" => {}
            other => {
                return Err(CraftoriaError::forbidden(
                    "SSRF_SCHEME_BLOCKED",
                    format!("URL scheme '{other}' is blocked; only http and https are allowed"),
                ));
            }
        }

        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(CraftoriaError::forbidden(
                "SSRF_CREDENTIALS_BLOCKED",
                "embedded URL credentials are not permitted",
            ));
        }

        let host = parsed
            .host_str()
            .ok_or_else(|| CraftoriaError::validation("INVALID_URL", "URL is missing a host"))?;
        let host_clean = trim_ipv6_brackets(host).to_string();
        let port = parsed.port_or_known_default().unwrap_or(443);

        let pinned_addrs = self.resolve_and_check_host(&host_clean, port).await?;

        Ok(PinnedTarget {
            url: parsed,
            host: host_clean,
            port,
            pinned_addrs,
        })
    }

    /// Validate and resolve a raw `(host, port)` pair (used by both URL guard and `D6` proxy tunnel).
    pub async fn resolve_and_check_host(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>> {
        let host_clean = trim_ipv6_brackets(host);
        if host_clean.is_empty() {
            return Err(CraftoriaError::validation(
                "INVALID_URL",
                "host cannot be empty",
            ));
        }

        // Reject literal blocked IPs immediately (including metadata 169.254.0.0/16 even if private allowed).
        if let Ok(ip) = host_clean.parse::<IpAddr>() {
            self.check_ip(ip, false)?;
            return Ok(vec![SocketAddr::new(ip, port)]);
        }

        let lower = host_clean.to_ascii_lowercase();
        let is_overridden = self.dns_overrides.contains_key(&lower);

        if !self.allow_private_network
            && !is_overridden
            && (lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal"))
        {
            return Err(CraftoriaError::forbidden(
                "SSRF_BLOCKED",
                format!("hostname '{host_clean}' is blocked by SSRF policy"),
            ));
        }

        let addrs: Vec<SocketAddr> = if let Some(overridden) = self.dns_overrides.get(&lower) {
            overridden
                .iter()
                .map(|sa| SocketAddr::new(sa.ip(), if sa.port() == 0 { port } else { sa.port() }))
                .collect()
        } else {
            tokio::net::lookup_host((host_clean, port))
                .await
                .map_err(|e| CraftoriaError::ProviderUnavailable {
                    code: "NETWORK_ERROR",
                    message: format!("DNS resolution failed for '{host_clean}': {e}"),
                    retryable: true,
                })?
                .collect()
        };

        if addrs.is_empty() {
            return Err(CraftoriaError::ProviderUnavailable {
                code: "NETWORK_ERROR",
                message: format!("DNS resolution returned no addresses for '{host_clean}'"),
                retryable: true,
            });
        }

        let skip_private_for_override = is_overridden && self.allow_overridden_private;
        for addr in &addrs {
            self.check_ip(addr.ip(), skip_private_for_override)?;
        }

        Ok(addrs)
    }

    fn check_ip(&self, ip: IpAddr, skip_private_for_override: bool) -> Result<()> {
        if is_link_local_or_metadata(ip) {
            return Err(CraftoriaError::forbidden(
                "SSRF_BLOCKED",
                format!("link-local or metadata IP '{ip}' is blocked by SSRF policy"),
            ));
        }
        if !self.allow_private_network && !skip_private_for_override && is_blocked_ip(ip) {
            return Err(CraftoriaError::forbidden(
                "SSRF_BLOCKED",
                format!("private, loopback, or reserved IP '{ip}' is blocked by SSRF policy"),
            ));
        }
        Ok(())
    }

    /// Execute an HTTP GET request with IP pinning and hop-by-hop redirect SSRF validation.
    pub async fn get_with_redirect_guard(
        &self,
        raw_url: &str,
        timeout: Duration,
        max_bytes: usize,
        extra_headers: Option<&HeaderMap>,
    ) -> Result<GuardedHttpResponse> {
        let mut current_url = raw_url.to_string();
        let initial_origin = url::Url::parse(raw_url)
            .ok()
            .and_then(|u| url_origin_key(&u));

        for hop in 0..=self.max_redirects {
            let pinned = self.validate_and_resolve_url(&current_url).await?;
            let client = build_pinned_client(&pinned, timeout)?;
            let mut req = client
                .get(pinned.url.clone())
                .header(reqwest::header::USER_AGENT, "CraftoriaAgent/0.1");
            if let Some(hdrs) = extra_headers {
                let same_origin =
                    initial_origin.is_some() && initial_origin == url_origin_key(&pinned.url);
                if same_origin {
                    req = req.headers(hdrs.clone());
                } else {
                    req = req.headers(strip_sensitive_headers(hdrs));
                }
            }

            let resp = req.send().await.map_err(|e| {
                if e.is_timeout() {
                    CraftoriaError::ProviderTimeout(format!(
                        "request to '{}' timed out",
                        pinned.host
                    ))
                } else {
                    CraftoriaError::ProviderUnavailable {
                        code: "NETWORK_ERROR",
                        message: format!("HTTP request to '{}' failed: {e}", pinned.host),
                        retryable: true,
                    }
                }
            })?;

            let status = resp.status();
            if status.is_redirection() {
                if hop >= self.max_redirects {
                    return Err(CraftoriaError::bad_request(
                        "TOO_MANY_REDIRECTS",
                        format!("exceeded maximum {} redirects", self.max_redirects),
                    ));
                }
                let Some(loc) = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                else {
                    return Err(CraftoriaError::bad_request(
                        "INVALID_REDIRECT",
                        "redirect response missing Location header",
                    ));
                };
                let next = pinned.url.join(loc).map_err(|e| {
                    CraftoriaError::bad_request(
                        "INVALID_REDIRECT",
                        format!("invalid redirect URL: {e}"),
                    )
                })?;
                current_url = next.to_string();
                continue;
            }

            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_string();

            let bytes = read_capped_body(resp, max_bytes).await?;
            return Ok(GuardedHttpResponse {
                final_url: pinned.url.to_string(),
                status: status.as_u16(),
                content_type,
                body: bytes,
            });
        }

        Err(CraftoriaError::bad_request(
            "TOO_MANY_REDIRECTS",
            "exceeded redirect limit",
        ))
    }

    /// Build a `reqwest::Client` pinned to a validated `PinnedTarget` with automatic redirects disabled.
    pub fn build_pinned_client(
        &self,
        pinned: &PinnedTarget,
        timeout: Duration,
    ) -> Result<reqwest::Client> {
        build_pinned_client(pinned, timeout)
    }
}

#[derive(Debug, Clone)]
pub struct PinnedTarget {
    pub url: Url,
    pub host: String,
    pub port: u16,
    pub pinned_addrs: Vec<SocketAddr>,
}

#[derive(Debug, Clone)]
pub struct GuardedHttpResponse {
    pub final_url: String,
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

fn build_pinned_client(pinned: &PinnedTarget, timeout: Duration) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .connect_timeout(timeout.min(Duration::from_secs(15)));

    // Pin DNS resolution strictly to the validated IP(s) to eliminate DNS-rebinding TOCTOU.
    if let Some(&first_addr) = pinned.pinned_addrs.first() {
        builder = builder.resolve_to_addrs(&pinned.host, &[first_addr]);
        // Also ensure port override works when dns_overrides specifies a test port.
        let _ = first_addr;
    }

    builder
        .build()
        .map_err(|e| CraftoriaError::Internal(format!("failed to build HTTP client: {e}")))
}

async fn read_capped_body(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return Err(CraftoriaError::PayloadTooLarge(format!(
            "response size {len} bytes exceeds limit of {max_bytes} bytes"
        )));
    }

    let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| CraftoriaError::ProviderUnavailable {
            code: "NETWORK_ERROR",
            message: format!("failed reading response body: {e}"),
            retryable: true,
        })?
    {
        let remaining = max_bytes.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() > remaining {
            buf.extend_from_slice(&chunk[..remaining]);
            break;
        } else {
            buf.extend_from_slice(&chunk);
        }
    }
    Ok(buf)
}

fn trim_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

pub fn is_link_local_or_metadata(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return mapped.is_link_local();
            }
            if let Some(compat) = v6.to_ipv4()
                && !v6.is_loopback()
                && !v6.is_unspecified()
            {
                return compat.is_link_local();
            }
            let segs = v6.segments();
            // Link-local fe80::/10 or AWS IPv6 IMDS fd00:ec2::254
            (segs[0] & 0xffc0) == 0xfe80 || segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
        }
    }
}

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                // CGNAT 100.64.0.0/10
                || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
                // IETF protocol assignments 192.0.0.0/24
                || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
                // Benchmarking 198.18.0.0/15
                || (octets[0] == 198 && (octets[1] & 0b1111_1110) == 18)
                // Reserved 240.0.0.0/4
                || octets[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(mapped));
            }
            if let Some(compat) = v6.to_ipv4()
                && !v6.is_loopback()
                && !v6.is_unspecified()
            {
                return is_blocked_ip(IpAddr::V4(compat));
            }
            let segs = v6.segments();
            // NAT64 well-known prefix 64:ff9b::/96 (check embedded IPv4)
            if segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0
            {
                let v4 = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    (segs[6] & 0xff) as u8,
                    (segs[7] >> 8) as u8,
                    (segs[7] & 0xff) as u8,
                );
                return is_blocked_ip(IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Unique local fc00::/7
                || (segs[0] & 0xfe00) == 0xfc00
                // Link-local fe80::/10
                || (segs[0] & 0xffc0) == 0xfe80
                // Deprecated site-local fec0::/10
                || (segs[0] & 0xffc0) == 0xfec0
                // 6to4 2002::/16 (embeds arbitrary IPv4)
                || segs[0] == 0x2002
                // Teredo 2001:0000::/32
                || (segs[0] == 0x2001 && segs[1] == 0x0000)
        }
    }
}

pub(crate) fn url_origin_key(url: &Url) -> Option<(String, String, u16)> {
    let host = trim_ipv6_brackets(url.host_str()?).to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap_or(0);
    Some((url.scheme().to_ascii_lowercase(), host, port))
}

pub(crate) fn strip_sensitive_headers(hdrs: &HeaderMap) -> HeaderMap {
    let mut cleaned = HeaderMap::new();
    for (k, v) in hdrs {
        let lower = k.as_str().to_ascii_lowercase();
        if lower == "authorization"
            || lower == "proxy-authorization"
            || lower == "cookie"
            || lower == "x-api-key"
            || lower == "x-subscription-token"
            || lower.contains("token")
            || lower.contains("secret")
            || lower.contains("key")
        {
            continue;
        }
        cleaned.append(k.clone(), v.clone());
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blocks_private_loopback_metadata_and_disallowed_schemes() {
        let policy = SsrfPolicy::strict();
        for bad in [
            "http://127.0.0.1:8080/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://172.16.0.1/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://localhost/admin",
            "http://metadata.google.internal/computeMetadata/v1/",
            "file:///etc/passwd",
            "gopher://127.0.0.1:70/",
            "http://user:pass@example.com/",
        ] {
            let err = policy.validate_and_resolve_url(bad).await.unwrap_err();
            assert_eq!(
                err.http_status(),
                axum::http::StatusCode::FORBIDDEN,
                "expected 403 for {bad}, got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn blocks_dns_rebinding_into_private_range() {
        let mut policy = SsrfPolicy::strict();
        policy.dns_overrides.insert(
            "rebind.evil.test".into(),
            vec![SocketAddr::new(
                IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 5)),
                80,
            )],
        );
        let err = policy
            .validate_and_resolve_url("https://rebind.evil.test/secret")
            .await
            .unwrap_err();
        assert_eq!(err.error_code(), "SSRF_BLOCKED");
    }
}
