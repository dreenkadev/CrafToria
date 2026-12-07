use serde::{Deserialize, Serialize};

use crate::core::types::{ProviderHealth, ProviderType};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub provider_type: ProviderType,
    pub base_url: Option<String>,
    pub secret_ref_id: Option<String>,
    pub config_json: serde_json::Value,
    pub enabled: bool,
    pub health_status: ProviderHealth,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRecord {
    pub id: String,
    pub provider_id: String,
    pub model_name: String,
    pub display_name: Option<String>,
    pub context_window: u32,
    pub supports_streaming: bool,
    pub supports_tools: bool,
    pub supports_vision: bool,
    pub supports_audio: bool,
    #[serde(default)]
    pub supports_image_generation: bool,
    #[serde(default)]
    pub supports_stt: bool,
    #[serde(default)]
    pub supports_tts: bool,
    pub input_cost_micro_usd_per_1k: i64,
    pub output_cost_micro_usd_per_1k: i64,
    pub enabled: bool,
}

/// Capabilities required by a single model turn (`A6`, `A7`, `AC-A6-001`, `J1`–`J6`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequiredCapabilities {
    pub streaming: bool,
    pub tools: bool,
    pub vision: bool,
    pub audio: bool,
    #[serde(default)]
    pub image_generation: bool,
    #[serde(default)]
    pub stt: bool,
    #[serde(default)]
    pub tts: bool,
    pub min_context_window: u32,
}

impl RequiredCapabilities {
    pub fn satisfied_by(&self, model: &ModelRecord) -> bool {
        if self.tools && !model.supports_tools {
            return false;
        }
        if self.vision && !model.supports_vision {
            return false;
        }
        if self.audio && !model.supports_audio {
            return false;
        }
        if self.image_generation && !model.supports_image_generation {
            return false;
        }
        if self.stt && !model.supports_stt {
            return false;
        }
        if self.tts && !model.supports_tts {
            return false;
        }
        if self.min_context_window > 0 && model.context_window < self.min_context_window {
            return false;
        }
        // Note: streaming capability is checked as preference or falls back cleanly to non-streaming
        // per FR-A8-001 / A8 Error Handling ("Provider lacks streaming: emit full response as single event").
        true
    }

    pub fn mismatch_reason(&self, model: &ModelRecord) -> Option<String> {
        if self.tools && !model.supports_tools {
            return Some(format!(
                "model '{}' does not support tool calling",
                model.model_name
            ));
        }
        if self.vision && !model.supports_vision {
            return Some(format!(
                "model '{}' does not support vision",
                model.model_name
            ));
        }
        if self.audio && !model.supports_audio {
            return Some(format!(
                "model '{}' does not support audio",
                model.model_name
            ));
        }
        if self.image_generation && !model.supports_image_generation {
            return Some(format!(
                "model '{}' does not support image generation",
                model.model_name
            ));
        }
        if self.stt && !model.supports_stt {
            return Some(format!(
                "model '{}' does not support speech-to-text transcription",
                model.model_name
            ));
        }
        if self.tts && !model.supports_tts {
            return Some(format!(
                "model '{}' does not support text-to-speech synthesis",
                model.model_name
            ));
        }
        if self.min_context_window > 0 && model.context_window < self.min_context_window {
            return Some(format!(
                "model '{}' context window {} < required {}",
                model.model_name, model.context_window, self.min_context_window
            ));
        }
        None
    }
}
