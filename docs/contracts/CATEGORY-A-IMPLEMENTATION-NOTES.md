# Craftoria Category A — Implementation & Integration Notes

**Branch:** `db-agent-a`  
**Scope:** Category A (`A1`–`A10`: Agent Runtime & Intelligence)

## 1. Implemented Features (`A1`–`A10`)

| ID | Feature | Primary Module(s) |
|---|---|---|
| `A1` | Autonomous Tool-Calling Loop | `crates/craftoria/src/agent/runtime/engine.rs`, `task_repo.rs` |
| `A2` | Multi-Step Reasoning | `crates/craftoria/src/agent/runtime/planner.rs`, `agent/domain.rs` |
| `A3` | Tool Calling | `crates/craftoria/src/tools/executor.rs`, `registry.rs`, `builtins.rs` |
| `A4` | Context Management | `crates/craftoria/src/agent/context/manager.rs`, `tokens.rs` |
| `A5` | Context Compaction | `crates/craftoria/src/agent/context/compactor.rs` |
| `A6` | Provider Router | `crates/craftoria/src/providers/router.rs`, `registry.rs`, `capabilities.rs` |
| `A7` | Model Fallback | `crates/craftoria/src/providers/fallback.rs`, `retry.rs` |
| `A8` | Response Streaming | `crates/craftoria/src/agent/runtime/streaming.rs`, `api/ws.rs`, `api/openai_compat.rs` |
| `A9` | Session Management | `crates/craftoria/src/agent/session/service.rs`, `repository.rs` |
| `A10` | Conversation History | `crates/craftoria/src/agent/history/service.rs`, `repository.rs` |

## 2. Category B Boundary & Shared Contracts

- Category B (`B1`–`B6` Persistent Memory) is consumed exclusively via `crates/craftoria/src/contracts/memory.rs` (`MemoryPort`) and documented in `docs/contracts/CATEGORY-A-MEMORY-CONTRACT.md`.
- Category A does **not** issue SQL queries against `memories` or `memories_fts`, and ships `NoopMemoryPort` as a fail-safe default when Category B is not yet wired into `CraftoriaPorts`.
- Additional minimal read-only ports (`SkillPort`, `WorkspacePort`) live in `crates/craftoria/src/contracts/` so Category C and Category G implementations can be wired cleanly without touching `agent/`.

## 3. Specification Alignment & Recorded Schema/Doc Observations

Master documentation was **not** modified. Three implementation-level observations were encountered and reconciled cleanly within the existing schema:

1. **`models.max_output_tokens` (`CRAFTORIA-AGENT-RUNTIME-DESIGN.md` §7 vs. `CRAFTORIA-DATABASE-SCHEMA.md` §12):**  
   `AGENT-RUNTIME-DESIGN.md` references `models.context_window - max_output_tokens`, while the authoritative SQL DDL `models` table has `context_window` without a `max_output_tokens` column. Implemented via `RuntimeConfig::default_max_output_tokens` (capped at `context_window / 2`) so no DDL alteration is needed.
2. **Approval Action Hash (`CRAFTORIA-SECURITY-ARCHITECTURE.md` §14 #3 vs. `CRAFTORIA-DATABASE-SCHEMA.md` §12):**  
   `SECURITY-ARCHITECTURE.md` requires parameter-bound approval hashes, while `approvals` DDL uses `payload_redacted_json` rather than a dedicated `action_hash` column. `ApprovalService` computes SHA-256 over `("tool_call", tool_name, canonical_json(args))` and persists `action_hash` inside `payload_redacted_json`, verifying it strictly before tool dispatch.
3. **`PRAGMA foreign_keys = ON` in SQLx Migrations (`CRAFTORIA-DATABASE-SCHEMA.md` §12):**  
   SQLite ignores `PRAGMA foreign_keys = ON` inside transactions (such as SQLx migration transactions). Enabled `.foreign_keys(true)` directly on `SqliteConnectOptions` in `storage/sqlite.rs` so every read and write pool connection enforces FKs.
4. **Preset Naming (`CRAFTORIA-DOCUMENTATION-CONSISTENCY-AUDIT.md` `FIND-07`):**  
   Seeded built-in `permission_profiles` using canonical names `Restricted`, `Standard`, and `Trusted` in `migrations/0002_seed_builtins.sql`.
