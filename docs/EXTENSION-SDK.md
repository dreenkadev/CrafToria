# CrafToria Extension SDK (`L7`)

CrafToria's Extension SDK provides versioned contracts, JSON Schema helpers, permission validation, and test harnesses for building safe extensions across three integration points:

1. **Plugins (`L1`)** — Declarative `PluginManifest` (`sdk_version = "1.0"`) supporting `subprocess_rpc`, `http`, and `sdk_in_process` runtimes.
2. **Custom Tools (`D8` / `M7`)** — Fluent `SdkToolBuilder` & `ExtensionTool` trait aligned with `ToolRegistry`.
3. **Custom Provider Adapters (`L2`)** — Uniform `ProviderAdapter` trait with explicit capability declaration (`AdapterCapabilities`), secret injection via `I4`, and SSRF verification.

## Versioning & Compatibility

- Current SDK version: `craftoria::sdk::CURRENT_SDK_VERSION` (`"1.0"`)
- Supported versions: `["1.0", "1.1"]`
- Unknown or incompatible SDK versions fail fast at validation/registration time with `SDK_VERSION_MISMATCH`.

## Security Guarantees

All third-party extensions remain untrusted by default (`SECURITY-ARCHITECTURE` §18):

- Newly installed plugins start in `lifecycle_state = 'installed'`, `approval_status = 'pending'`, and `enabled = false`.
- Explicit validation (`validate_plugin_manifest`) and human permission approval (`I1`, `I3`) are required before activation.
- Plugins cannot shadow built-in tools (`BUILTIN_TOOL_NAMES`), declare `prohibited` risk tiers, or access unapproved `I4` secrets.
- `subprocess_rpc` plugins run with `env_clear()`, workspace-scoped `cwd`, memory limits, output caps, and timeouts. Crashing or timing out automatically transitions the plugin to `failed` and disables its tools without crashing CrafToria.
- Extension outputs are redacted (`I4`) and structurally delimited (`I10`).

## Example: Defining an `ExtensionTool` (`L7`)

```rust
use async_trait::async_trait;
use serde_json::{Value, json};
use craftoria::core::{Result, RiskTier};
use craftoria::sdk::{ExtensionTool, SdkToolBuilder, SdkToolDefinition, SdkTestHarness};
use craftoria::tools::{ToolContext, ToolHandlerOutput};

struct EchoUpperTool;

#[async_trait]
impl ExtensionTool for EchoUpperTool {
    fn definition(&self) -> Result<SdkToolDefinition> {
        SdkToolBuilder::new("echo_upper", "Converts input text to uppercase")
            .param("text", "string", "Input string", true)
            .risk_tier(RiskTier::Low)
            .read_only(true)
            .build()
    }

    async fn invoke(&self, _ctx: &ToolContext, args: Value) -> Result<ToolHandlerOutput> {
        let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
        Ok(ToolHandlerOutput::text(text.to_uppercase()))
    }
}
```

## Example: Plugin Manifest (`manifest.json`)

```json
{
  "name": "repo-formatter",
  "version": "1.0.0",
  "sdk_version": "1.0",
  "description": "Formats project files in a sandboxed subprocess",
  "permissions": ["filesystem:read", "process:exec"],
  "runtime": {
    "type": "subprocess_rpc",
    "command": "python3",
    "args": ["plugin.py"],
    "timeout_secs": 15
  },
  "tools": [
    {
      "name": "format_check",
      "description": "Run formatting check on target file",
      "risk_tier": "medium",
      "read_only": true,
      "parameters_schema": {
        "type": "object",
        "properties": {
          "path": { "type": "string" }
        },
        "required": ["path"],
        "additionalProperties": false
      }
    }
  ]
}
```
