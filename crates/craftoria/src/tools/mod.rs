pub mod artifacts;
pub mod browser;
pub mod builtins;
pub mod custom;
pub mod executor;
pub mod filesystem;
pub mod git;
pub mod logs;
pub mod mcp;
pub mod multimodal;
pub mod patch;
pub mod process;
pub mod registry;
pub mod ssrf;
pub mod terminal;
pub mod web;

use std::sync::Arc;

pub use artifacts::SaveArtifactTool;
pub use browser::{
    BrowserCloseTool, BrowserExtractTool, BrowserInteractTool, BrowserManager, BrowserNavigateTool,
    BrowserScreenshotTool,
};
pub use builtins::register_builtin_tools;
pub use custom::{
    CustomHandlerSpec, CustomToolHandler, parse_and_validate_custom_handler,
    reload_persisted_custom_tools,
};
pub use executor::{ToolControlSignal, ToolExecutionOutcome, ToolExecutor};
pub use filesystem::register_filesystem_tools_with_checkpoints;
pub use git::{
    GitBranchTool, GitCommitTool, GitDiffTool, GitLogTool, GitPushTool, GitResetTool, GitStageTool,
    GitStatusTool,
};
pub use logs::{
    ExecutionLogService, ToolExecutionFilter, ToolExecutionLogEntry, ToolExecutionPage,
};
pub use mcp::{
    CreateMcpServerInput, McpManager, McpServerRecord, McpSyncSummary, UpdateMcpServerInput,
};
pub use multimodal::{
    AnalyzeImageTool, GenerateImageTool, ProcessDocumentTool, TextToSpeechTool,
    TranscribeAudioTool, register_category_j_tools,
};
pub use patch::PatchFileTool;
pub use process::{
    ProcessInputTool, ProcessKillTool, ProcessListTool, ProcessManager, ProcessOutputSnapshot,
    ProcessOutputTool, ProcessSnapshot, ProcessSpawnTool, ProcessStatus, SpawnOptions,
};
pub use registry::{
    BUILTIN_TOOL_NAMES, DiscoverToolsTool, RegisterToolExtendedInput, RegisterToolInput,
    ToolContext, ToolDefinition, ToolDiscoveryFilter, ToolExecutionRecord, ToolHandler,
    ToolHandlerOutput, ToolRegistry, ToolSpecForModel, UpdateToolInput, filter_tool_definitions,
};
pub use ssrf::{GuardedHttpResponse, PinnedTarget, SsrfPolicy};
pub use terminal::{TerminalTool, classify_command_risk, inspect_invocation_risk};
pub use web::{WebFetchTool, WebSearchTool};

use crate::core::config::ToolsConfig;

/// Register all Category D built-in tool handlers (`D2`, `D3`, `D4`, `D5`, `D6`, `D10`) into `registry`.
pub fn register_category_d_tools(
    registry: &ToolRegistry,
    config: &ToolsConfig,
    processes: &ProcessManager,
    ssrf: &SsrfPolicy,
    browser: &BrowserManager,
    terminal_timeout_secs: u64,
) {
    register_builtin_tools(registry);

    // D3 — Terminal
    registry.register_handler(Arc::new(TerminalTool {
        processes: processes.clone(),
        default_timeout_secs: terminal_timeout_secs.clamp(1, 900),
    }));

    // D4 — Process management
    registry.register_handler(Arc::new(ProcessSpawnTool {
        processes: processes.clone(),
    }));
    registry.register_handler(Arc::new(ProcessListTool {
        processes: processes.clone(),
    }));
    registry.register_handler(Arc::new(ProcessOutputTool {
        processes: processes.clone(),
    }));
    registry.register_handler(Arc::new(ProcessInputTool {
        processes: processes.clone(),
    }));
    registry.register_handler(Arc::new(ProcessKillTool {
        processes: processes.clone(),
    }));

    // D5 — Web Fetch & Search
    registry.register_handler(Arc::new(WebFetchTool::new(
        ssrf.clone(),
        config.web_fetch_max_bytes,
        config.web_timeout_secs,
    )));
    registry.register_handler(Arc::new(WebSearchTool::new(
        ssrf.clone(),
        config.search_provider.clone(),
        config.search_endpoint.clone(),
        config.web_timeout_secs,
    )));

    // D6 — Browser Automation
    registry.register_handler(Arc::new(BrowserNavigateTool {
        browser: browser.clone(),
    }));
    registry.register_handler(Arc::new(BrowserInteractTool {
        browser: browser.clone(),
    }));
    registry.register_handler(Arc::new(BrowserExtractTool {
        browser: browser.clone(),
    }));
    registry.register_handler(Arc::new(BrowserScreenshotTool {
        browser: browser.clone(),
    }));
    registry.register_handler(Arc::new(BrowserCloseTool {
        browser: browser.clone(),
    }));

    // D10 — Tool Discovery
    registry.register_handler(Arc::new(DiscoverToolsTool {
        registry: registry.clone(),
    }));
}

/// Register Category G workspace/file/patch/git/artifact tools (`G2`, `G3`, `G4`, `G5`, `G7`)
/// and attach `CheckpointService` to built-in `D2` write tools.
pub fn register_category_g_tools(
    registry: &ToolRegistry,
    checkpoints: &crate::workspace::CheckpointService,
    patches: &crate::workspace::PatchService,
    git: &crate::workspace::GitService,
    artifacts: &crate::workspace::ArtifactService,
) {
    register_filesystem_tools_with_checkpoints(registry, Some(checkpoints.clone()));

    // G3 — Patch Management
    registry.register_handler(Arc::new(PatchFileTool {
        patches: patches.clone(),
    }));

    // G4 — Git Integration
    registry.register_handler(Arc::new(GitStatusTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitDiffTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitLogTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitBranchTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitStageTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitCommitTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitPushTool { git: git.clone() }));
    registry.register_handler(Arc::new(GitResetTool { git: git.clone() }));

    // G5 — Artifact Management
    registry.register_handler(Arc::new(SaveArtifactTool {
        artifacts: artifacts.clone(),
    }));
}
