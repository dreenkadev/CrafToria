# CRAFTORIA — AGENT RUNTIME & ORCHESTRATION DESIGN

## 1. Document Overview

| Field | Value |
|---|---|
| **Product** | Craftoria |
| **Tagline** | U World. U Agents. U Quests. |
| **Document Title** | Craftoria Agent Runtime & Orchestration Design |
| **Version / Status** | v1.0 — Implementation-Ready Runtime Specification |
| **Date** | 26 November 2026 |
| **Language / Runtime** | Rust + Tokio Async Runtime + SQLite WAL (`sqlx`) |
| **Source Documents** | [CRAFTORIA-IMPLEMENTATION-REFERENCE.md](./CRAFTORIA-IMPLEMENTATION-REFERENCE.md), [CRAFTORIA-FEATURE-CATALOG.md](./CRAFTORIA-FEATURE-CATALOG.md), [CRAFTORIA-FEATURE-SPECIFICATIONS.md](./CRAFTORIA-FEATURE-SPECIFICATIONS.md), [CRAFTORIA-DATABASE-SCHEMA.md](./CRAFTORIA-DATABASE-SCHEMA.md), [CRAFTORIA-API-CONTRACT.md](./CRAFTORIA-API-CONTRACT.md), [CRAFTORIA-SECURITY-ARCHITECTURE.md](./CRAFTORIA-SECURITY-ARCHITECTURE.md), [CRAFTORIA-UI-UX-SPECIFICATION.md](./CRAFTORIA-UI-UX-SPECIFICATION.md), [CRAFTORIA-WORLD-GAME-DESIGN.md](./CRAFTORIA-WORLD-GAME-DESIGN.md), [CRAFTORIA-TECHNICAL-ARCHITECTURE.md](./CRAFTORIA-TECHNICAL-ARCHITECTURE.md) |

All nine required source documents were located and reviewed in full. This document specifies the internal Rust execution engine, state machine, context/memory pipeline, provider routing, tool pipeline, multi-agent orchestration, and task recovery without duplicating `CRAFTORIA-TESTING-STRATEGY.md`.

---

## 2. Product Principles

1. **Runtime Independence:** Agent execution runs in Tokio independent of World View or WebSocket clients (`F3`, `AC-F3-001`).
2. **Backend Source of Truth:** `tasks`, `task_events`, `subagent_runs`, and `approvals` in SQLite WAL are authoritative.
3. **Human Control:** Users can monitor, steer (`M4`), clarify (`M3`), pause (`F9`), resume, or cancel tasks at any time.
4. **Bounded Autonomy & Safety:** High autonomy never bypasses `I3` `High`-risk approvals, `I2` `Deny > Allow` rules, `I6` workspace boundaries, or `W42` compute budgets.
5. **Provider-Agnostic & Recoverable:** Supports OpenAI-compatible, Anthropic-compatible, Ollama, and custom providers (`L2`) with crash-safe recovery (`K6`).

---

## 3. Agent Runtime Overview

```mermaid
flowchart TB
    API["API / Scheduler / Channels"] --> TM["Task Manager (K7)"]
    TM --> ENGINE["Agent Runtime Engine (A1)"]
    ENGINE --> CTX["Context Manager (A4, A5)"]
    CTX --> MEM["Memory Manager (B1-B6)"]
    CTX --> SKILL["Skill Loader (C2, C3)"]
    ENGINE --> PROV["Provider Router & Adapters (A6, A7, L2)"]
    ENGINE --> EXEC["Tool Executor (A3, D1-D11)"]
    EXEC --> PERM["Permission Evaluator (I1, I2, D9)"]
    PERM --> APP["Approval Manager (I3)"]
    ENGINE --> ORCH["Multi-Agent Orchestrator (E1-E9)"]
    ENGINE & EXEC & ORCH --> STATE["Execution State Manager (SQLite)"]
    STATE --> PUB["Event Publisher (EventBus -> WS & World)"]
```

---

## 4. Runtime Components

| Component | Responsibilities & I/O | State Owned | Dependencies & Failure Behavior |
|---|---|---|---|
| **Agent Runtime Engine (`A1`)** | Drives iterative reasoning/tool loop per task; enforces iteration/token/time caps. | In-flight loop state (`iteration_count`) | Depends on Context, Provider, ToolExecutor, Orchestrator. Emits `task.*`, `stream.*`. |
| **Agent Instance / Main Agent (`E5`)** | Configured `agents` row bound to `role_id`, `workspace_id`, `permission_profile_id`. | `agents.status` | Main Agent acts as root orchestrator. |
| **Subagent (`E1`, `E3`)** | Isolated child worker executing a scoped `brief` under `permission_profile_id <= parent`. | `subagent_runs` | Failure isolated from sibling subagents; reports error/summary to parent (`E8`). |
| **Agent Session (`A9`, `A10`)** | Ordered conversation container (`sessions`, `messages`) with compaction state. | `sessions`, `messages` | Shared across Web/CLI/Channels (`H9`). |
| **Task Manager & Execution State (`K7`)** | Persists `tasks` and `task_events` transitions atomically; enforces `W42` budget checks. | `tasks`, `task_events` | Fails closed if SQLite write fails. |
| **Context Manager (`A4`, `A5`)** | Assembles & token-budgets prompt layers; performs compaction (`A5`) preserving raw `messages`. | Transient prompt buffer | Truncates/compacts gracefully; never drops `I1`–`I3` or `I10` boundaries. |
| **Memory Manager (`B1`–`B6`)** | Scoped FTS5 retrieval (`memories_fts`) and curation isolated by `(scope_type, scope_id)`. | `memories` | Read failure degrades gracefully (proceeds without memory). |
| **Provider Router & Adapters (`A6`, `A7`, `L2`)** | Normalizes OpenAI/Anthropic/Ollama/Custom requests, handles `A7` fallback & `K5` usage. | `providers`, `models`, `usage_records` | Checks capability compatibility before fallback. |
| **Tool Registry & Executor (`D1`–`D11`, `M7`)** | Validates JSON schemas, enforces `D9`/`I1`/`I2`/`I6`, runs tools in `I5` sandbox, logs `D11`. | `tools`, `tool_executions` | Returns structured tool error to model on failure. |
| **Permission Evaluator & Approval Mgr (`I1`–`I3`)** | Evaluates `Prohibited > Deny > Allow`; pauses `AWAITING_APPROVAL` with action hash. | `permission_profiles`, `approvals` | Fails closed (`deny_all`) on missing/corrupt profile or timeout. |
| **Multi-Agent Orchestrator (`E1`–`E9`)** | Spawns bounded `subagent_runs`, manages parallel DAG/fan-out (`E2`), aggregates (`E8`). | `subagent_runs` | Enforces max depth & concurrency limits. |
| **Event Publisher** | Publishes `EventEnvelope` to `EventBus` (`task.*`, `subagent.*`, `tool.*`, `approval.*`). | None | Lagged consumers never block Runtime. |

---

## 5. Autonomous Execution Loop (`A1`)

```mermaid
sequenceDiagram
    participant U as User / Scheduler
    participant TM as Task Manager
    participant CTX as Context & Memory
    participant PR as Provider Router
    participant SEC as Security & Approval (I1-I3)
    participant TL as Tool Executor (D1-D11)

    U->>TM: Submit Request (1-3. Validate & Resolve Agent/Session)
    TM->>CTX: 4-6. Load History, Scoped Memory (B1-B6) & Skills (C2)
    loop Until Final Answer or Termination Limit
        CTX->>PR: 7-8. Select Model & Send Normalized Request
        PR-->>TM: 9. Stream Deltas (stream.text_delta) or Complete Response
        alt 10. Tool Calls Present
            TM->>SEC: 11-12. Validate Args (M7) & Evaluate I1/I2/I6
            opt High Risk / Policy Requires Approval
                SEC->>U: 13. Pause AWAITING_APPROVAL (I3) & Wait
            end
            SEC->>TL: 14-15. Execute Authorized Tool (I5 Stripped Env)
            TL-->>CTX: 16. Append Redacted Result (I4/I10) & Persist task_events
        else 17-21. No Tool Calls / Final Response
            TM->>TM: Persist Assistant Message, Artifacts & Usage (K5)
        end
    end
```

### Loop Control & Termination Safeguards

- **Max Iterations (`tasks.iteration_count`):** Configurable per agent/task (`PROPOSED`: default `25`, max `100`) to prevent infinite reasoning loops.
- **Token & Spend Caps (`W42` / `K5`):** Checked before every model call against `compute_budgets`; exceeding cap executes `action_on_exceed` (`pause` or `fail`).
- **Cancellation & Steering Check:** Checked at every iteration boundary and awaited via `tokio::select!` during streaming/tool execution (`M4`).
- **Timeouts & Retries:** Bounded per-turn model timeout and `F8` exponential backoff; non-retryable errors (`401`, `403`, invalid schema) fail immediately.
- **Provider Normalization:** Adapters translate provider-specific tool formats (OpenAI `tool_calls`, Anthropic `tool_use` blocks, Ollama JSON tool calls) into one internal `ToolCallRequest { id, name, arguments_json }` struct.

---

## 6. Agent State Machine (`tasks.status`)

Verified directly against `CRAFTORIA-DATABASE-SCHEMA.md` (L669–670) and `CRAFTORIA-IMPLEMENTATION-REFERENCE.md` (Section 4.2). The 9 authoritative persisted `tasks.status` values are:
`CREATED`, `PLANNING`, `AWAITING_APPROVAL`, `RUNNING`, `PAUSED`, `WAITING_FOR_INPUT`, `COMPLETED`, `FAILED`, `CANCELLED`.
*(Sub-states such as `WaitingForModel`, `WaitingForTool`, `Delegating`, `Recovering` are tracked as transient runtime phases / `task_events.event_type` inside `RUNNING` so the DB schema remains clean and compatible.)*

```mermaid
stateDiagram-v2
    [*] --> CREATED
    CREATED --> PLANNING: Start / Dequeue
    CREATED --> CANCELLED: Cancel
    PLANNING --> RUNNING: Plan Ready
    PLANNING --> FAILED: Validation / Provider Error
    RUNNING --> AWAITING_APPROVAL: High-Risk Gate (I3)
    AWAITING_APPROVAL --> RUNNING: Approved (Action Hash Valid)
    AWAITING_APPROVAL --> FAILED: Denied / Expired
    AWAITING_APPROVAL --> CANCELLED: Task Cancelled
    RUNNING --> WAITING_FOR_INPUT: Clarify (M3)
    WAITING_FOR_INPUT --> RUNNING: User Reply
    RUNNING --> PAUSED: User Pause (F9) / Budget Cap (W42)
    PAUSED --> RUNNING: Resume (F9)
    RUNNING --> COMPLETED: Final Response
    RUNNING --> FAILED: Unrecoverable Error / Max Iterations
    RUNNING --> CANCELLED: User Cancel (M4)
    FAILED --> PLANNING: Manual Retry
```

- **State Separation:** `agents.status` (`idle`/`running`/`paused`/`waiting`/`failed`/`disabled`), `tasks.status` (9 states above), `tool_executions.status` (`pending`/`approved`/`denied`/`running`/`succeeded`/`failed`/`timed_out`), and `sessions.status` (`active`/`paused`/`archived`) are tracked independently.
- **Terminal States:** `COMPLETED`, `FAILED` (until explicit `POST /api/v1/tasks/{id}/retry`), and `CANCELLED`.

---

## 7. Context Management (`A4`, `A5`)

```mermaid
flowchart LR
    SYS["1. Trusted System & Role Instructions (Highest Priority)"] --> SK["2. Enabled Skill Instructions (C2, C3)"]
    SK --> MEM["3. Scoped Memories (B1-B3)"]
    MEM --> HIST["4. Compaction Summary + Recent Messages (A5, A10)"]
    HIST --> FILES["5. Workspace File Refs (G6) & I10-Tagged Untrusted Inputs"]
    FILES --> TOOLS["6. Permitted Tool Schemas Only (D9, D10, M7)"]
```

- **Assembly & Token Budgeting:** Context Manager reserves output token headroom (`models.context_window - max_output_tokens`) and fills slots in priority order above.
- **Compaction (`A5`):** When history approaches budget (`PROPOSED`: `75%` of context window), older turns are summarized into `sessions.compaction_summary` (`compacted_until_msg_id`), while **all raw `messages` remain untouched in SQLite**. Compaction never strips `I1`–`I3` or `I10` system rules.
- **No Hidden CoT Exposure:** Internal provider reasoning/scratchpad tokens are never exposed as authoritative user instructions; users inspect clean step summaries, `task_events`, and `tool_executions`.

---

## 8. Memory Integration (`B1`–`B6`)

- **Retrieval:** At turn start, `MemoryManager` queries `memories_fts` strictly filtered by `WHERE scope_type = ? AND scope_id = ?` (`user`, `project` = `workspace_id`, `agent`, or `session`), excluding expired rows (`expires_at`).
- **Lifecycle:**
  - *Added/Updated:* Explicitly curated by user (`POST /api/v1/memories`) or extracted from trusted user instructions/task outcomes after `I4` secret scrubbing.
  - *Untrusted Isolation:* Content from `D5`/`D6`/`D7`/`F5` (`I10`) is **never** auto-promoted to trusted system/user memory rules (`B4`).
  - *Subagent Boundary:* Subagents receive only `project` memory for their granted `workspace_id` and their own `session`/`subagent` scratch—never unrelated workspaces.

---

## 9. Provider Routing and Model Adapters (`A6`, `A7`, `L2`)

- **Uniform Adapter Trait (`ModelAdapter`):** Normalizes `ChatRequest` (`messages`, `tools`, `temperature`, `max_tokens`, `stream`), `StreamChunk` (`TextDelta`, `ToolCallDelta`, `Usage`, `Done`), and `ProviderError` (`RateLimited`, `Timeout`, `AuthInvalid`, `ContextExceeded`, `ServerError`).
- **Adapters:** OpenAI-Compatible (covers OpenAI + custom endpoints), Anthropic Messages API, and Ollama local API.
- **Selection & Safe Fallback (`A7`):**
  1. Resolve `task` override → `agent.preferred_model_id` → `agent_roles.default_model_id` → system default.
  2. Filter candidates by required capabilities (`supports_tools`, `supports_vision`, `context_window >= required_tokens`). **Fallback never silently picks a model lacking required tool-calling or vision support.**
  3. On `RateLimited` / `Timeout` / `5xx`, apply `F8` backoff and try next compatible fallback provider, recording `usage_records` (`K5`) per attempt.

---

## 10. Tool Execution Pipeline (`A3`, `D1`–`D11`)

```mermaid
flowchart LR
    CALL["1-2. Model ToolCall + Registry Lookup (D1)"] --> SCHEMA["3-4. JSON Schema Validate (M7)"]
    SCHEMA --> PERM["5. Policy Check (I1/I2/D9/I6)"]
    PERM -->|Prohibited / Deny| REJECT["Return Policy Denial + Audit (I7)"]
    PERM -->|High Risk / Ask| APP["6. Approval Gate (I3)"]
    APP -->|Denied/Expired| REJECT
    APP -->|Approved| ENV["7. Select Env (I5 Stripped Env / Sandbox)"]
    PERM -->|Low / Allowed| ENV
    ENV --> RUN["8-9. Execute w/ Timeout & Cancel (D4)"]
    RUN --> NORM["10-12. Cap Output, I4 Redact, I10 Wrap, Log D11"]
    NORM --> CTX["13-14. Update Context & Emit tool.*"]
```

- **Supported Tool Sources:** Filesystem (`D2`), Terminal (`D3`), Process (`D4`), Web (`D5`), Browser (`D6`), MCP (`D7`, `trust_approved=1`), Custom (`D8`), Plugins (`L1`).
- **Error & Duplicate Protection:** Tool errors return structured JSON `{ "error": "...", "retryable": false }` to the model so it can adapt. Non-idempotent side-effecting tools (e.g., `D3` shell, `G4` `git push`, `write_file`) are **never** auto-retried blindly on uncertain timeout.

---

## 11. Human-in-the-Loop and Session Steering (`I3`, `M3`, `M4`)

```mermaid
sequenceDiagram
    participant RT as Agent Runtime
    participant APP as Approval Manager (I3)
    participant DB as SQLite
    participant UI as User (Quick Control / Dashboard / Channel)

    RT->>APP: Queue High-Risk Tool (Action Hash Bound)
    APP->>DB: Txn: approvals(pending) + tasks(AWAITING_APPROVAL)
    APP-->>UI: Notify H8 (approval.requested)
    UI->>APP: POST /api/v1/approvals/{id}/decide (approved)
    APP->>DB: Txn: approvals(approved) + audit_logs + tasks(RUNNING)
    APP->>RT: Verify Hash & Dispatch Tool
```

- **Clarification (`M3`) vs. Approval (`I3`):** `M3` (`WAITING_FOR_INPUT`) resolves missing user intent/parameters; `I3` (`AWAITING_APPROVAL`) gates `Medium`/`High`-risk security actions. `M3` replies can never grant `Prohibited` tools.
- **Live Session Steering (`M4`, `POST /api/v1/sessions/{id}/steer`):**
  - `redirect`: Injects a high-priority user steering message at the next iteration boundary (or aborts current model stream cleanly).
  - `clarify`: Resumes `WAITING_FOR_INPUT` task with user input.
  - `cancel`: Immediately triggers Tokio cancellation token, kills `D4` child process groups, cancels child `subagent_runs` (`E9`), and marks pending `approvals` as `cancelled`.

---

## 12. Multi-Agent Orchestration (`E1`–`E9`)

```mermaid
flowchart TB
    MAIN["Main Agent (Orchestrator)"] -->|Delegate E1 + Role E4| SA1["Subagent A (Isolated A4/B6, Profile <= Parent)"]
    MAIN -->|Delegate E1 + Role E4| SA2["Subagent B (Isolated A4/B6, Profile <= Parent)"]
    SA1 -->|Result Contract| AGG["Result Aggregator (E8)"]
    SA2 -->|Result Contract| AGG
    AGG --> MAIN
```

- **Delegation Contract (`subagent_runs`):** Main Agent provides `role_id`, `brief`, `workspace_id`, `permission_profile_id` (`<= parent_profile`), `root_correlation_id`, and `depth`.
- **Safeguards Against Unbounded Spawning (`E9`):**
  - `max_delegation_depth`: `PROPOSED` default `3` (`depth >= 1`).
  - `max_concurrent_subagents`: `PROPOSED` default `4` per parent task.
  - Cascading cancellation (`M4`) terminates all descendants cleanly.

---

## 13. Parallel Execution (`E2`)

```mermaid
flowchart LR
    T1["Step 1: Analyze Repo (Subagent A)"] --> T3["Step 3: Synthesize Report (Main Agent)"]
    T2["Step 2: Fetch Docs (Subagent B)"] --> T3
```

- **When Parallel vs. Sequential:** Independent read/research tasks run concurrently via Tokio `JoinSet` bounded by semaphore; tasks mutating the **same workspace files** run sequentially or on partitioned file scopes to avoid edit conflicts (`E3`).
- **Failure Isolation:** One failed subagent branch reports its error to the parent/aggregator without crashing sibling branches (`AC-E2-001`, `AC-M5-001`).

---

## 14. Agent Isolation (`E3`)

- **Context & Memory:** Each agent/subagent has an isolated `A4` prompt buffer and queries `memories` strictly by its own `(scope_type, scope_id)`.
- **Workspace & Secrets:** `I6` canonical path checks confine file/Git tools to the assigned `workspace_id`; `I4` strips secrets from child process environments (`I5`) and temp directories.
- **Permissions:** Subagents never inherit permissions exceeding `parent_profile ∩ assigned_profile`.

---

## 15. Automation Integration (`F1`–`F9`)

```mermaid
flowchart LR
    CRON["Persistent Scheduler (scheduled_jobs)"] -->|Atomic Txn: Update next_run_at + Insert task| TM["Task Manager"]
    HOOK["Event Hook (F4, max_depth)"] -->|On EventBus Match| TM
    WH["Webhook Ingress (F5, HMAC + I10)"] -->|202 Accepted| TM
    TM --> ENGINE["Agent Runtime Engine"]
```

- Scheduled/triggered tasks execute under the target agent's `I1` profile. If an unattended `F1`/`F6` job hits a `High`-risk `I3` gate, it pauses at `AWAITING_APPROVAL` and emits an `H8` notification (never auto-approving).

---

## 16. Task Recovery (`K6`, `K7`)

```mermaid
flowchart LR
    BOOT["Backend Startup (K6)"] --> SCAN["Query tasks WHERE status IN ('RUNNING', 'PLANNING')"]
    SCAN --> MARK["Transition to PAUSED (or FAILED if non-recoverable) + Log task_events"]
    MARK --> USER["User Resumes Manually or Retries"]
```

- **Operation Retry Classification:**
  1. **Safe to Retry:** Read-only tools (`read_file`, `list_dir`, `web_fetch` GET), idempotent provider calls.
  2. **Retryable with Idempotency:** API `POST` with `Idempotency-Key`, `quests/{id}/claim`.
  3. **Verify Before Retry:** `write_file` / `patch` (check `G7` checkpoint / current file hash).
  4. **Not Automatically Retryable:** Arbitrary `D3` shell commands, `G4` `git push`, `D6` form submissions, `M9` restore—must surface to user/model rather than blind replay.

---

## 17. Batch Execution and Workflow Pipelines (`M5`, `M6`)

- **Batch Execution (`M5`):** Processes `batches` items concurrently up to `E2` cap; respects `W42` budget (pauses remaining items on cap exceed); partial failures do not discard succeeded items (`AC-M5-001`).
- **Workflow Pipelines (`M6`):** Deterministic DAG (`workflows`) validated for cycles at creation. Each node invokes Agent Runtime or a tool under explicit `I1`/`I3` rules; conditional branches evaluate prior step outputs (`AC-M6-001`).

---

## 18. Self-Learning Skills (`M1`, `C5`, `C6`)

1. **Pattern Detection & Draft:** Agent identifies recurring workflow and drafts a candidate `SKILL.md` (`source_type = 'self_learned'`).
2. **Validation (`C6`):** Backend validates Markdown frontmatter, tool existence (`D1`), and requested permissions.
3. **Mandatory Staging & Approval (`I3`):** Skill persists with `approval_status = 'pending', enabled = 0` and creates an `approvals` request (`skill_activation`).
4. **Zero Self-Escalation:** Even if approved, a self-learned skill cannot grant tools outside the active agent's `I1` profile (`AC-M1-002`).

---

## 19. Execution Observability (`K1`–`K5`, `D11`)

Every runtime execution records: `task_id`, `agent_id`, `session_id`, `parent_task_id`, `subagent_run_id`, `correlation_id`, `provider_id`, `model_id`, `tool_executions` (redacted via `I4`), `duration_ms`, `input_tokens`, `output_tokens`, `estimated_cost_micro_usd` (`usage_records`), `retry_count`, `approvals`, `error_json`, and final `tasks.status`. User-facing summaries remain separate from internal `tracing` spans (`K1`).

---

## 20. Agent-World Integration

```mermaid
flowchart LR
    RT["Agent Runtime"] -->|task.*, subagent.*, tool.*, approval.*| BUS["EventBus"]
    BUS -->|Non-Blocking| WA["World Event Adapter"]
    WA -->|Update world_agent_bindings| WLD["World Simulation"]
    WA -->|world.activity_*| WS["WebSocket (H4)"]
```

- Uses exact `CRAFTORIA-API-CONTRACT.md` events (`agent.status_changed`, `task.started`, `task.paused`, `task.resumed`, `task.completed`, `task.failed`, `task.cancelled`, `subagent.spawned`, `subagent.completed`, `tool.execution_started`, `approval.requested`).
- **One-Way Guarantee:** Duplicate or lagged events are deduplicated via `world_agent_bindings.last_event_id`; World View failures never pause or affect Agent Runtime.

---

## 21. Performance and Resource Management

| Limit (`PROPOSED` Defaults) | Value | Purpose |
|---|---|---|
| `max_concurrent_tasks` | `4` | Prevents CPU/RAM exhaustion on low-end hosts |
| `max_concurrent_subagents` | `4` per parent | Bounds `E2` fan-out |
| `max_delegation_depth` | `3` | Prevents recursive delegation bombs (`E9`) |
| `max_reasoning_iterations` | `25` (max `100`) | Prevents infinite tool loops (`A1`) |
| `tool_output_cap` | `1 MiB` | Prevents context & DB bloat (`D3`/`D4`) |
| `EventBus` channel capacity | `1024` | Bounds memory; drops stale visual frames before stalling agents |

---

## 22. Testing Requirements

Detailed test cases belong in `CRAFTORIA-TESTING-STRATEGY.md`. Runtime testing covers four boundaries:
1. **Unit:** Loop termination, `A4` token budgeting, `I1`/`I2` evaluation, `A7` capability-matched fallback, `E1` non-escalation.
2. **Integration:** SQLite `tasks`/`task_events` state machine, `I3` action-hash binding, `F1`/`F7` scheduler transactions, `M1` skill staging.
3. **Failure Injection:** Provider `429`/timeout, `D3` timeout kill, mid-run crash + `K6` recovery, lagged `EventBus` subscriber.
4. **End-to-End:** Full streaming task → subagent delegation → `I3` approval → `W40` artifact + `W38` world projection.

---

## 23. Feature Traceability — 111 Agent Features

```mermaid
flowchart TB
    AGENT_MOD["agent/ (A1-A5, A8-A10, M2-M4)"] --> PROV_MOD["providers/ (A6, A7, L2, K5)"]
    AGENT_MOD --> ORCH_MOD["agent/orchestrator (E1-E9)"]
    AGENT_MOD --> TOOLS_MOD["tools/ (D1-D11, J1-J7, L1, M7)"]
    AGENT_MOD --> SKILLS_MOD["skills/ (C1-C6, M1)"]
    AGENT_MOD --> MEM_MOD["memory/ (B1-B6)"]
    AGENT_MOD --> WS_MOD["workspace/ (G1-G8)"]
    AUTO_MOD["automation/ (F1-F9, M5, M6, H5-H7)"] --> AGENT_MOD
    AGENT_MOD & TOOLS_MOD & AUTO_MOD --> SEC_MOD["security/ (I1-I10)"]
```

| Feature IDs | Owning Module | Supporting Modules | Runtime Interaction & Persistence | API / Event & Security Dependencies |
|---|---|---|---|---|
| **A1–A5, A8–A10** | `agent/` | `providers/`, `memory/`, `security/` | Core loop, planning, tool-call dispatch, `A4`/`A5` context, SSE/WS stream; `tasks`, `task_events`, `sessions`, `messages` | `/api/v1/sessions*`, `/api/v1/tasks*`, `task.*`, `stream.*`; `I4`, `I8`, `I9`, `I10` |
| **A6, A7** | `providers/` | `observability/` | Capability-filtered model selection & fallback; `providers`, `models` | `/api/v1/providers*`, `/api/v1/models`; `I4` key injection |
| **B1–B6** | `memory/` | `agent/`, `security/` | FTS5 retrieval & curation scoped by `(scope_type, scope_id)`; `memories`, `memories_fts` | `/api/v1/memories*`; `I4` redaction, `E3` isolation |
| **C1–C6** | `skills/` | `agent/`, `tools/`, `security/` | `SKILL.md` parse, lazy `C2`/`C3` load, `C6` validation; `skills` | `/api/v1/skills*`, `skill.proposed`; `I3` approval, `enabled=0` |
| **D1–D11** | `tools/` | `workspace/`, `security/`, `observability/` | Schema check, `D9`/`I2`/`I3`, `I5` sandbox, `D11` log; `tools`, `mcp_servers`, `tool_executions` | `/api/v1/tools*`, `/api/v1/mcp-servers*`, `tool.*`; `I4`, `I5`, `I6`, `I10` |
| **E1–E9** | `agent/orchestrator` | `agent/`, `security/` | Bounded `subagent_runs`, `E2` parallel `JoinSet`, `E8` aggregation, `E9` cancel; `agents`, `agent_roles`, `subagent_runs` | `/api/v1/agents*`, `/api/v1/tasks/{id}/delegate`, `subagent.*`; `E1 <= parent`, `E3` |
| **F1–F9** | `automation/` | `agent/`, `events/`, `storage/` | Persistent cron/jobs, `F4` hooks (`max_depth`), `F5` webhooks, `F6` heartbeat, `F8` retry, `F9` pause; `scheduled_jobs`, `event_hooks`, `webhooks` | `/api/v1/jobs*`, `/api/v1/hooks*`, `/webhooks/{route_token}`, `job.*`; `I3`, `I8`, `I10` |
| **G1–G8** | `workspace/` | `tools/`, `security/` | `I6` canonical root, `G2`/`G3` edit/patch, `G4` Git, `G5` artifacts, `G7` checkpoints, `G8` rollback; `workspaces`, `artifacts`, `checkpoints` | `/api/v1/workspaces*`, `/api/v1/artifacts*`, `/api/v1/checkpoints*`; `I3`, `I6`, `I7` |
| **H1–H10** | `api/` & `apps/web/` | `automation/`, `security/` | Gateway, WS `H4`, Telegram/Discord/WhatsApp (`H5`–`H7`), `H8` alerts, `H9` multi-channel, `H10` devices; `devices`, `channel_connections`, `notifications` | `/api/v1/ws`, `/api/v1/channels*`, `/api/v1/devices*`; `I4`, `I8`, `I9`, `4401` |
| **I1–I10** | `security/` | All runtime modules | Profiles, `Deny > Allow`, action-bound `I3`, `I4` secret scrub, `I5` sandbox, `I6` paths, `I7` audit, `I8`/`I9` auth, `I10` delimiting | `/api/v1/approvals*`, `/api/v1/permission-profiles*`, `/api/v1/audit-logs`, `approval.*` |
| **J1–J7** | `tools/` & `providers/` | `agent/`, `workspace/` | Vision, image gen, audio STT/TTS, bounded doc extraction; `messages`, `artifacts` | `/api/v1/sessions/{id}/messages`; `I10` untrusted media |
| **K1–K9** | `observability/` | `storage/`, `agent/` | `tracing` spans, redacted logs, error tracking, metrics, `K5` usage/cost, `K6` startup recovery, `K8` health; `usage_records`, `compute_budgets` | `/health`, `/api/v1/usage`, `/api/v1/metrics`, `/api/v1/system/*`; `I4` |
| **L1–L7** | `core/`, `tools/`, `providers/`, `api/` | `security/`, `storage/` | Plugin lifecycle (`L1`), adapters (`L2`), OpenAI API (`L3`), CLI (`L4`), Figment (`L5`), export (`L6`), SDK (`L7`); `plugins`, `app_settings` | `/v1/chat/completions`, `/v1/models`; `I3`, `I4`, `I5`, `I8` |
| **M1–M9** | `agent/`, `skills/`, `automation/`, `storage/` | `security/`, `workspace/` | Self-learned skills (`M1`), `M2` goals, `M3` clarify, `M4` steer, `M5` batches, `M6` workflows, `M7` schemas, `M8` export, `M9` backup | `/api/v1/workflows*`, `/api/v1/batches*`, `/api/v1/backups*`; `I3`, `I4`, `backups:admin` |

---

## 24. Runtime Risks

1. **Unbounded Context or Tool Output Growth:** Mitigated by `A5` compaction (`75%` threshold) and `1 MiB` `tool_output_cap`.
2. **Duplicate Side-Effects on Crash Recovery:** Mitigated by `K6` marking interrupted `RUNNING` tasks as `PAUSED`/`FAILED` rather than blindly re-executing non-idempotent tools.
3. **Subagent File Contention:** Mitigated by sequential/partitioned scheduling when multiple subagents edit the same `workspace_id`.

---

## 25. Unresolved Decisions

- `OD-RT-1`: Default `max_reasoning_iterations` (`25`), `max_delegation_depth` (`3`), and `max_concurrent_subagents` (`4`) require benchmark tuning (`Section 21`).
- `OD-RT-2`: Exact `F8` default retry count and exponential backoff schedule (`FEATURE-SPECS` L2896).
- `OD-RT-3`: Exact `A5` compaction trigger percentage (`75%` proposed) and summary retention count.
- `OD-RT-4`: Pending `I3` approval expiration TTL (`300s` interactive vs. `24h` async, always fail-closed per `OD-SEC-8`).

---

## 26. Implementation Dependencies

- **Phase 2 (Agent Core):** `tasks`/`task_events`, `sessions`/`messages`, `A1`–`A10`, `I1`–`I4`, `I6`, `D1`–`D4`, `D9`–`D11`, `L2`.
- **Phase 4 (Agent-World Integration):** `EventBus` → `WorldEventAdapter` → `world_agent_bindings`.
- **Phase 5 (Expansion):** `E1`–`E9` subagents, `F1`–`F9` scheduler/hooks/webhooks, `M1`–`M9` workflows/batches/self-learning skills, `D5`–`D8` web/browser/MCP/custom tools.

---

## 27. Implementation Readiness Checklist

- [x] All 9 source documents reviewed and cross-referenced.
- [x] All 12+ runtime components, inputs/outputs, and failure boundaries defined.
- [x] 21-step autonomous execution loop and loop-termination safeguards specified.
- [x] Authoritative 9-state `tasks.status` machine verified against `CRAFTORIA-DATABASE-SCHEMA.md`.
- [x] Provider-agnostic adapter trait and capability-safe `A7` fallback defined.
- [x] Tool execution pipeline, `I3` HITL/steering, `E1`–`E9` orchestration, and `K6` recovery classified.
- [x] All 12 required Mermaid diagrams included and aligned with `CRAFTORIA-API-CONTRACT.md`.
- [x] All 111 Agent Features (`A1`–`M9`) traced to owning/supporting modules.
- [ ] Prototype tuning pending for `OD-RT-1` through `OD-RT-4`.
