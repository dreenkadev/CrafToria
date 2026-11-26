# Craftoria Category B — Memory System Integration Contract

**Owning Scope:** Category B (`B1`–`B6`) on branch `db-agent-b`  
**Module:** `crates/craftoria/src/memory/` (with shared foundation in `core/`, `storage/`, `events/`, `security/`, `api::memory`)

---

## 1. Boundary & Responsibilities

| Responsibility | Owner | Notes |
|---|---|---|
| Persistent, User, Project, Session Memory (`B1`–`B4`) | **Category B (`memory/`)** | Sole writer/reader for `memories` & `memories_fts`. |
| Scoped FTS5 Search & BM25 Ranking (`B5`) | **Category B (`memory/search.rs`)** | Enforces `(scope_type, scope_id)` predicates before ranking. |
| Curation, Dedup, Supersession, Expiry, Promotion (`B6`) | **Category B (`memory/curation.rs`, `policy.rs`)** | Enforces `E3` subagent isolation, `I4` redaction, `I10` trust boundaries. |
| Prompt Assembly & Token Budgeting (`A4`, `A5`) | **Category A (`agent/`)** | Consumes `MemoryRuntimePort::retrieve_for_context*` and orders/truncates into model prompts. |
| Gateway Routing & AuthN (`H3`, `I8`, `I9`) | **Category H (`api/`)** | Mounts `MemoryRouter` (or wraps `MemoryService`) under `/api/v1/memories*` after populating `CallerContext`. |

**Strict Isolation Guarantees:**
- Category B does **not** implement an Agent Runtime loop, Context Manager (`A4`/`A5`), or Tool Executor.
- Category A **must not** issue direct SQL queries against `memories` or `memories_fts`; all reads and writes pass through `MemoryRuntimePort`.

---

## 2. Primary Runtime Contract (`MemoryRuntimePort`)

Defined in `crates/craftoria/src/memory/service.rs` and re-exported from `craftoria::memory::MemoryRuntimePort`:

1. **`retrieve_for_context(&caller, RuntimeMemoryContextRequest) -> Result<ScopedMemoryBundle, CraftoriaError>`**
   - Called at turn start by Category A (`A4` Context Management).
   - Queries permitted scopes independently (`Project` if `workspace_id.is_some()`, `Agent`, `Session` if `session_id.is_some()`, `User` if `user_id.is_some()`).
   - If `workspace_id` is `None`, Project memory lookup is skipped cleanly (`FR-B3`).
   - Returns `ScopedMemoryBundle` with `.precedence_ordered()` iterating in authoritative order:
     **`Project` (`B3`) > `Agent` > `Session` (`B4`) > `User` (`B2`)** (satisfying `FR-B2-002`).
   - By default (`include_untrusted = false`), records with `trust_level = untrusted_external` are excluded from trusted prompt injection (`I10`).

2. **`retrieve_for_context_best_effort(&caller, RuntimeMemoryContextRequest) -> Result<ScopedMemoryBundle, CraftoriaError>`**
   - Matches `CRAFTORIA-AGENT-RUNTIME-DESIGN.md` Section 4:
     - Authorization/isolation violations (`Forbidden`, `BadRequest`) **always fail closed**.
     - Transient storage read failures degrade gracefully to an empty `ScopedMemoryBundle` while logging a structured `tracing::warn!`.

3. **`store_memory(&caller, CreateMemoryInput) -> Result<MemoryWriteOutcome, CraftoriaError>`**
   - Validates content (`1..=32768` bytes), normalizes tags, scrubs secrets (`I4`), deduplicates within `(scope_type, scope_id)`, optionally supersedes an outdated record atomically, and emits `memory.updated` (for non-`Session` scopes).

4. **`update_memory` / `delete_memory` / `search_scoped` / `promote_session_memory` / `cleanup_scope` / `purge_expired`**
   - Enforces `MemoryPolicy` on every mutation and read:
     - `Agent` / `Subagent` callers cannot read or write `Project` memories outside their `granted_workspace_id`, `Session` memories outside their `active_session_id`, or `Agent` memories belonging to another agent (`E3`).
     - Subagents (`is_subagent = true`) cannot overwrite/delete `User` or `Project` memories or records authored by another agent unless explicitly flagged.
     - Untrusted external callers (`caller.untrusted_origin = true`) or `UntrustedExternal` payloads cannot write or auto-promote into `User` or `Project` scopes (`I10`, `FR-B4-002`).

---

## 3. Caller Security Context (`CallerContext`)

Category A and Category H must construct `CallerContext` (`craftoria::security::CallerContext`):
- `CallerContext::owner(user_id, scopes)` — Dashboard / API requests (`"memories:read"`, `"memories:write"`).
- `CallerContext::main_agent(agent_id, granted_workspace_id, active_session_id)` — Main agent turns.
- `CallerContext::subagent(agent_id, parent_agent_id, granted_workspace_id, active_session_id)` — Isolated subagent turns (`E3`).
- `CallerContext::system()` — Internal maintenance / cleanup.
- Set `.with_untrusted_origin(true)` whenever processing external tool outputs (`D5`/`D6`/`D7`/`F5`).

---

## 4. Internal Event Bus Contract (`memory.updated`)

Published via `EventBus` (`craftoria::events::EventBus`) **after** the SQLite transaction commits:
- `event_type`: `"memory.updated"`
- `producer`: `"memory-svc"`
- `aggregate_id`: `memory.scope_id`
- `payload`: `{ "memory_id", "scope_type", "scope_id", "action", "updated_at" }` (metadata only; never includes raw content or secrets)
- **Session Isolation (`API-CONTRACT` L2067):** `MemoryScopeType::Session` mutations are **not** broadcast on the global `memory.updated` stream.

---

## 5. HTTP Group G Contract (`MemoryRouter`)

Implemented in `crates/craftoria/src/api/memory.rs` as a `tower::Service<http::Request<String>>`:
- `GET /api/v1/memories?scope_type=...&scope_id=...&q=...&tags=...&cursor=...&limit=...` (`memories:read`)
- `POST /api/v1/memories` (`memories:write`, supports `Idempotency-Key` header)
- `PATCH /api/v1/memories/{id}` (`memories:write`)
- `DELETE /api/v1/memories/{id}` (`memories:write`)

---

## 6. Database Schema & Migrations Notes

- `migrations/0001_initial_schema.sql` preserves the exact verbatim DDL from `CRAFTORIA-DATABASE-SCHEMA.md` Section 12 (all 49 tables + `memories_fts` + 29 indexes).
- `migrations/0002_memories_fts_triggers_and_curation.sql` adds **only backward-compatible additive extensions** for Category B:
  1. `ALTER TABLE memories ADD COLUMN content_hash TEXT`, `superseded_by TEXT`, `trust_level TEXT`, `created_by_agent_id TEXT` (reconciling `CRAFTORIA-FEATURE-SPECIFICATIONS.md` L961 `superseded_by` proposal with `CRAFTORIA-DATABASE-SCHEMA.md` L752).
  2. External-content FTS5 sync triggers (`trg_memories_ai`, `trg_memories_ad`, `trg_memories_au`) required for SQLite `content='memories'` FTS5 synchronization.
  3. Polymorphic deletion triggers (`trg_workspaces_delete_project_memories`, `trg_sessions_delete_session_memories`) implementing `DATABASE-SCHEMA` L356 (`workspaces -> memories` cascade) and session scratch cleanup without deleting promoted memories (`source_session_id ON DELETE SET NULL`).
  4. `memory_idempotency_records` table supporting restart-safe `Idempotency-Key` enforcement on `POST /api/v1/memories`.
