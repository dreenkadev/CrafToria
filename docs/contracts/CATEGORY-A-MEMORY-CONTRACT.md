# Category A ↔ Category B Integration Contract (Memory Boundary)

**Owner (Consumer):** Category A — Agent Runtime & Intelligence (`crates/craftoria/src/agent/context/`)  
**Provider (Implementer):** Category B — Memory System (`B1`–`B6`)  
**Contract Source:** `crates/craftoria/src/contracts/memory.rs`

## 1. Purpose

Category A (`A4` Context Management and `A5` Context Compaction) requires scoped long-term, project, agent, and session memory without duplicating persistent Memory storage, FTS5 search (`memories_fts`), or Memory curation logic.

Category A owns **what** context is assembled and budgeted for a model turn; Category B owns **how** memories are persisted, searched, curated, expired, and isolated in SQLite (`memories`, `memories_fts`).

## 2. Rust Interface (`contracts::memory::MemoryPort`)

Category B must provide a concrete implementation of:

```rust
#[async_trait]
pub trait MemoryPort: Send + Sync {
    async fn retrieve_for_context(
        &self,
        query: MemoryContextQuery,
    ) -> Result<Vec<MemorySlice>, MemoryPortError>;

    async fn record_session_note(
        &self,
        note: SessionMemoryNote,
    ) -> Result<(), MemoryPortError>;
}
```

### Query Contract (`MemoryContextQuery`)

| Field | Semantics & Security Rule |
|---|---|
| `user_id` | Owner identifier (`"default"` in single-user mode) for `B2` User Memory. |
| `agent_id` | Active agent ID for `agent`-scoped memories. |
| `session_id` | Active session ID (`A9`) for `B4` Session Memory. |
| `workspace_id` | Active session's `workspace_id` (`G1`). **When `None`, Category B must return zero `Project` memories (`FR-B3-002`).** |
| `query_text` | Current turn prompt / task goal used by `B5` Memory Search (`memories_fts`). |
| `allowed_scopes` | Explicit allowlist of `MemoryScopeType` (`User`, `Project`, `Agent`, `Session`). |
| `limit_per_scope` | Maximum snippets requested per scope so `A4` context budget is respected. |
| `is_subagent` | When `true`, Category B enforces `E3` subagent memory isolation. |

### Response Contract (`MemorySlice`)

- `content`: Must already pass `I4` secret redaction before leaving Category B. (Category A also applies `SecretRedactor` defensively.)
- `provenance_untrusted`: If the memory originated from untrusted external inputs (`I10`), Category B marks `true` so `A4` wraps it in `<<<CRAFTORIA_UNTRUSTED_CONTENT ...>>>`.
- `scope`: Explicit `MemoryScope` variant (`User`, `Project { workspace_id }`, `Agent { agent_id }`, `Session { session_id }`).

## 3. Defense-in-Depth Boundary Enforcement

Category A's `ContextManager` (`A4`) validates the `scope` of every returned `MemorySlice` against the active `(session_id, agent_id, workspace_id)` and drops any mismatched `Project`, `Session`, or `Agent` record.

## 4. Graceful Degradation & Wiring

- Category A ships `NoopMemoryPort` as a safe default fallback (`CRAFTORIA-AGENT-RUNTIME-DESIGN.md` Section 4: memory read failures degrade gracefully so agent turns proceed cleanly without memory).
- When Category B's `MemoryService` implements `MemoryPort`, wire it into `CraftoriaRuntime::builder().with_memory_port(Arc::new(memory_service))` (or `AppState`).
- Category A does **not** issue any SQL queries against `memories` or `memories_fts`.
