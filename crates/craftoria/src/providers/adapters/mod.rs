pub mod anthropic;
pub mod mock;
pub mod ollama;
pub mod openai;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::core::types::ProviderType;
use crate::providers::capabilities::ProviderRecord;
use crate::providers::types::{
    AudioTranscriptionRequest, AudioTranscriptionResponse, ImageGenerationRequest,
    ImageGenerationResponse, NormalizedChatRequest, NormalizedChatResponse, ProviderError,
    SpeechSynthesisRequest, SpeechSynthesisResponse, StreamChunk,
};

/// Explicitly declared capabilities for a `ProviderAdapter` (`L2`, `FR-L2-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AdapterCapabilities {
    pub streaming: bool,
    pub tool_calling: bool,
    pub vision: bool,
    pub audio: bool,
    pub image_gen: bool,
    pub stt: bool,
    pub tts: bool,
}

impl AdapterCapabilities {
    pub const fn all() -> Self {
        Self {
            streaming: true,
            tool_calling: true,
            vision: true,
            audio: true,
            image_gen: true,
            stt: true,
            tts: true,
        }
    }
}

/// Resolved call context passed to a `ProviderAdapter` at invocation time (`I4`).
#[derive(Debug, Clone)]
pub struct AdapterCallContext {
    pub provider_id: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
    pub config_json: serde_json::Value,
    pub allow_private_endpoints: bool,
}

impl AdapterCallContext {
    /// Apply resolved in-memory `api_key` (`I4`) honoring optional custom `auth_header`/`auth_prefix`
    /// and non-secret custom `headers` configured on custom providers (`FR-L2-002`).
    pub fn apply_auth_and_headers(
        &self,
        mut builder: reqwest::RequestBuilder,
    ) -> reqwest::RequestBuilder {
        if let Some(hdrs) = self.config_json.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in hdrs {
                if let Some(val_str) = v.as_str()
                    && !k.eq_ignore_ascii_case("authorization")
                    && !k.eq_ignore_ascii_case("x-api-key")
                {
                    builder = builder.header(k.as_str(), val_str);
                }
            }
        }
        if let Some(key) = &self.api_key {
            let auth_header = self
                .config_json
                .get("auth_header")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("authorization");
            let auth_prefix = self.config_json.get("auth_prefix").and_then(|v| v.as_str());
            let header_val = match auth_prefix {
                Some(p) => format!("{p}{key}"),
                None if auth_header.eq_ignore_ascii_case("authorization") => {
                    format!("Bearer {key}")
                }
                None => key.clone(),
            };
            builder = builder.header(auth_header, header_val);
        }
        builder
    }
}

/// Uniform AI provider abstraction (`L2`, `CRAFTORIA-AGENT-RUNTIME-DESIGN` Section 9).
#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    fn provider_type(&self) -> ProviderType;

    fn declared_capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities::all()
    }

    async fn chat_completion(
        &self,
        ctx: &AdapterCallContext,
        req: NormalizedChatRequest,
    ) -> Result<NormalizedChatResponse, ProviderError>;

    async fn stream_completion(
        &self,
        ctx: &AdapterCallContext,
        req: NormalizedChatRequest,
        tx: mpsc::Sender<StreamChunk>,
    ) -> Result<NormalizedChatResponse, ProviderError>;

    async fn health_check(&self, ctx: &AdapterCallContext) -> Result<u64, ProviderError>;

    async fn generate_image(
        &self,
        _ctx: &AdapterCallContext,
        req: ImageGenerationRequest,
    ) -> Result<ImageGenerationResponse, ProviderError> {
        Err(ProviderError::CapabilityMismatch(format!(
            "provider adapter does not support image generation for model '{}'",
            req.model_name
        )))
    }

    async fn transcribe_audio(
        &self,
        _ctx: &AdapterCallContext,
        req: AudioTranscriptionRequest,
    ) -> Result<AudioTranscriptionResponse, ProviderError> {
        Err(ProviderError::CapabilityMismatch(format!(
            "provider adapter does not support speech-to-text for model '{}'",
            req.model_name
        )))
    }

    async fn synthesize_speech(
        &self,
        _ctx: &AdapterCallContext,
        req: SpeechSynthesisRequest,
    ) -> Result<SpeechSynthesisResponse, ProviderError> {
        Err(ProviderError::CapabilityMismatch(format!(
            "provider adapter does not support text-to-speech for model '{}'",
            req.model_name
        )))
    }
}

/// Maps `ProviderRecord`s to concrete HTTP adapters or registered test/custom overrides.
#[derive(Clone)]
pub struct AdapterRegistry {
    http_client: reqwest::Client,
    custom_overrides: Arc<RwLock<HashMap<String, Arc<dyn ProviderAdapter>>>>,
}

impl Default for AdapterRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AdapterRegistry {
    pub fn new() -> Self {
        let http_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client build failed");
        Self {
            http_client,
            custom_overrides: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Override the adapter used for a specific `provider_id` (used for custom adapters or tests).
    pub fn register_override(
        &self,
        provider_id: impl Into<String>,
        adapter: Arc<dyn ProviderAdapter>,
    ) {
        let mut guard = self
            .custom_overrides
            .write()
            .expect("adapter overrides lock poisoned");
        guard.insert(provider_id.into(), adapter);
    }

    pub fn resolve_adapter(&self, provider: &ProviderRecord) -> Arc<dyn ProviderAdapter> {
        {
            let guard = self
                .custom_overrides
                .read()
                .expect("adapter overrides lock poisoned");
            if let Some(found) = guard.get(&provider.id) {
                return found.clone();
            }
        }

        match provider.provider_type {
            ProviderType::Openai | ProviderType::OpenaiCompatible | ProviderType::Custom => {
                Arc::new(openai::OpenAiCompatibleAdapter::new(
                    self.http_client.clone(),
                    provider.provider_type,
                ))
            }
            ProviderType::Anthropic => {
                Arc::new(anthropic::AnthropicAdapter::new(self.http_client.clone()))
            }
            ProviderType::Ollama => Arc::new(ollama::OllamaAdapter::new(self.http_client.clone())),
        }
    }
}

pub(crate) fn default_base_url(provider_type: ProviderType) -> &'static str {
    match provider_type {
        ProviderType::Openai => "https://api.openai.com/v1",
        ProviderType::Anthropic => "https://api.anthropic.com",
        ProviderType::Ollama => "http://127.0.0.1:11434",
        ProviderType::OpenaiCompatible | ProviderType::Custom => "",
    }
}

/// Post-DNS SSRF validation + IP-pinned `reqwest::Client` builder before dispatching
/// outbound provider HTTP requests (`I10`, `F-10`).
pub(crate) async fn verify_outbound_target(
    raw_url: &str,
    provider_type: ProviderType,
    allow_private_endpoints: bool,
) -> Result<reqwest::Client, ProviderError> {
    let parsed = url::Url::parse(raw_url)
        .map_err(|e| ProviderError::InvalidRequest(format!("invalid provider URL: {e}")))?;

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(ProviderError::InvalidRequest(format!(
            "blocked URL scheme '{}'",
            parsed.scheme()
        )));
    }

    let raw_host = parsed
        .host_str()
        .ok_or_else(|| ProviderError::InvalidRequest("provider URL missing host".into()))?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_host);
    let port = parsed.port_or_known_default().unwrap_or(443);

    // Always resolve DNS (even for Ollama or allow_private_endpoints) so hostnames resolving
    // to cloud metadata (169.254.0.0/16, fe80::/10, fd00:ec2::254) or private networks are caught.
    let mut resolved_addrs: Vec<std::net::SocketAddr> =
        if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            vec![std::net::SocketAddr::new(ip, port)]
        } else {
            tokio::net::lookup_host((host, port))
                .await
                .map_err(|e| ProviderError::TransportError(format!("DNS lookup failed: {e}")))?
                .collect()
        };

    if resolved_addrs.is_empty() {
        return Err(ProviderError::TransportError(
            "DNS lookup returned zero addresses".into(),
        ));
    }

    for addr in &resolved_addrs {
        let ip = addr.ip();
        if crate::tools::ssrf::is_link_local_or_metadata(ip) {
            return Err(ProviderError::InvalidRequest(format!(
                "blocked link-local/metadata IP '{ip}'"
            )));
        }
        if allow_private_endpoints {
            continue;
        }
        if provider_type == ProviderType::Ollama {
            // Without allow_private_endpoints, Ollama is restricted to loopback or public IPs (never RFC1918).
            if !ip.is_loopback() && crate::tools::ssrf::is_blocked_ip(ip) {
                return Err(ProviderError::InvalidRequest(format!(
                    "resolved IP '{ip}' is blocked by SSRF policy"
                )));
            }
        } else if crate::tools::ssrf::is_blocked_ip(ip) {
            return Err(ProviderError::InvalidRequest(format!(
                "resolved IP '{ip}' is blocked by SSRF policy"
            )));
        }
    }

    resolved_addrs.truncate(1);
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if host.parse::<std::net::IpAddr>().is_err()
        && let Some(&first) = resolved_addrs.first()
    {
        builder = builder.resolve_to_addrs(host, &[first]);
    }
    builder
        .build()
        .map_err(|e| ProviderError::TransportError(format!("failed to build HTTP client: {e}")))
}
