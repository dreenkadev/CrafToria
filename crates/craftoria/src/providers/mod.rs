pub mod adapters;
pub mod capabilities;
pub mod fallback;
pub mod registry;
pub mod retry;
pub mod router;
pub mod types;

pub use adapters::mock::MockProviderAdapter;
pub use adapters::{AdapterCallContext, ProviderAdapter};
pub use capabilities::{ModelRecord, ProviderRecord, RequiredCapabilities};
pub use fallback::{
    ExecutionAttemptReport, FallbackSwitchNotice, ModelFallbackExecutor, RoutedCompletionResult,
};
pub use registry::{CreateModelInput, CreateProviderInput, ProviderRegistry, UpdateProviderInput};
pub use retry::RetryPolicy;
pub use router::{ProviderRouter, ResolvedRouteCandidate};
pub use types::{
    MediaAttachment, NormalizedChatRequest, NormalizedChatResponse, ProviderError, ProviderMessage,
    StreamChunk, TokenUsage, ToolCallRequest,
};
